//! End-to-end acceptance tests for written derive providers over `core::derive::Derive`
//! and `core::meta::Type` in the single-database three-stage pipeline.

use std::path::Path;

use common::{
    InputDb,
    diagnostics::Severity,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{
    DriverDataBase,
    generation::{GenerationError, prepare_file, prepare_ingots},
    init_ingot,
};
use hir::{
    analysis::{
        semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
        ty::ty_check::BodyOwner,
    },
    hir_def::Func,
};
use url::Url;

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn assert_parses_cleanly(label: &str, source: &str) {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(
        errors.is_empty(),
        "test source `{label}` must parse cleanly without syntax errors: {errors:?}"
    );
}

fn load_standalone(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    assert_parses_cleanly(name, source);
    let url = Url::parse(&format!("file:///written-derive-test/{name}.fe")).unwrap();
    db.workspace().update(db, url, source.to_owned())
}

fn prepare_and_check_standalone(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let file = load_standalone(db, name, source);
    let prepared = prepare_file(db, file).unwrap_or_else(|err| {
        panic!(
            "unexpected generation error in {name}:\n{}",
            err.located(db)
        )
    });
    assert!(
        prepared,
        "expected `{name}` to observe and prepare at least one derive request"
    );
    let diags = collect_file_diagnostics(db, file);
    assert!(
        diags.is_empty(),
        "unexpected diagnostics in {name}:\n{diags}"
    );
    file
}

fn collect_file_diagnostics(db: &DriverDataBase, file: File) -> String {
    let ingot = db.top_mod(file).ingot(db);
    let hir = db.run_on_ingot(ingot);
    if hir.has_errors(db) {
        return hir.format_diags(db);
    }
    let semantic = db.mir_diagnostics_for_ingot(ingot);
    if semantic
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        return db.format_complete_diagnostics(&semantic);
    }
    String::new()
}

fn collect_ingot_diagnostics(db: &DriverDataBase, ingot_url: &Url) -> String {
    let ingot = db
        .workspace()
        .containing_ingot(db, ingot_url.clone())
        .expect("ingot in workspace");
    let hir = db.run_on_ingot(ingot);
    if hir.has_errors(db) {
        return hir.format_diags(db);
    }
    let semantic = db.mir_diagnostics_for_ingot(ingot);
    if semantic
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        return db.format_complete_diagnostics(&semantic);
    }
    String::new()
}

fn find_func<'db>(db: &'db DriverDataBase, file: File, name: &str) -> Func<'db> {
    db.top_mod(file)
        .all_funcs(db)
        .iter()
        .copied()
        .find(|func| {
            func.name(db)
                .to_opt()
                .is_some_and(|ident| ident.data(db) == name)
        })
        .unwrap_or_else(|| panic!("missing function `{name}`"))
}

fn eval_const(db: &DriverDataBase, file: File, name: &str) -> String {
    let owner = BodyOwner::Func(find_func(db, file, name), None);
    match eval_body_owner_const_with_args(
        db,
        owner,
        GenericSubst::for_body_owner(db, owner, Vec::new()),
        Vec::new(),
    )
    .outcome
    {
        EvalOutcome::Ready(value) => value.pretty_print(db),
        outcome => panic!("failed to evaluate `{name}`: {outcome:?}"),
    }
}

#[test]
fn identifier_metadata_is_checked_in_ctfe() {
    use hir::{
        analysis::semantic::{CtfeError, EvalFailure, SemConstId, SemConstValue, sem_const_eq},
        core::meta::MetaValue,
    };

    let mut db = new_db();
    let source = r#"
use core::meta::Ident
use names::NAMES

mod names {
    use core::meta::{Ident, field, field_name, ident, ident_of, type_of, variant, variant_name}

    struct Row { value: u8 }
    enum Choice { Default, Other }
    type Name = Ident

    pub const NAMES: (Name, Name, Name, Name, Name) = (
        ident([255, 65, 66, 0], 1, 3),
        ident_of([65, 66]),
        ident([65, 66], 1, 2),
        field_name(field(type_of<Row>(), 0)),
        variant_name(variant(type_of<Choice>(), 1)),
    )
}

const fn answer() -> (Ident, Ident, Ident, Ident, Ident) { NAMES }
"#;
    let file = load_standalone(&mut db, "checked_identifiers", source);
    fn eval(db: &DriverDataBase, file: File) -> EvalOutcome<'_, SemConstId<'_>> {
        let owner = BodyOwner::Func(find_func(db, file, "answer"), None);
        eval_body_owner_const_with_args(
            db,
            owner,
            GenericSubst::for_body_owner(db, owner, Vec::new()),
            Vec::new(),
        )
        .outcome
    }
    let diags = collect_file_diagnostics(&db, file);
    assert!(diags.is_empty(), "{diags}");
    let EvalOutcome::Ready(value) = eval(&db, file) else {
        panic!("expected CTFE to return the checked names");
    };
    let SemConstValue::Tuple { elems, .. } = value.value(&db) else {
        panic!("expected a constant tuple of identifier metadata");
    };
    assert_eq!(elems.len(), 5);
    assert!(sem_const_eq(&db, elems[0], elems[1]));
    let expected = [
        ("AB", Some((1, 3)), "ident("),
        ("AB", Some((0, 2)), "ident_of("),
        ("B", Some((1, 2)), "ident("),
        ("value", None, "field_name("),
        ("Other", None, "variant_name("),
    ];
    for (elem, (spelling, interval, constructor)) in elems.iter().zip(expected) {
        let SemConstValue::Meta {
            value: MetaValue::Ident(handle),
            ..
        } = elem.value(&db)
        else {
            panic!("expected an issued identifier");
        };
        let frozen = handle.freeze(&db);
        assert_eq!(frozen.spelling, spelling);
        assert_eq!(frozen.interval, interval);
        let Some(common::generation::FrozenDeclRef::Authored {
            file: origin,
            range,
        }) = frozen.operation
        else {
            panic!("expected an authored constructor call");
        };
        assert_eq!(Some(origin), file.url(&db));
        let start = usize::from(range.start());
        let end = usize::from(range.end());
        assert!(source[start..end].starts_with(constructor));
    }

    let invalid_inputs = [
        "ident_of([])",
        "ident_of([95])",
        "ident_of([102, 110])",
        "ident_of([97, 98, 32, 99, 100])",
        "ident_of([97, 58, 58, 98])",
        "ident_of([49, 120])",
        "ident_of([255])",
        "ident_of([97, 0])",
        "ident([97, 0], 0, 2)",
        "ident_of([97, 32])",
        "ident_of([32, 97])",
        "ident_of([97, 47, 47])",
    ];
    for (index, (expr, expected)) in invalid_inputs
        .into_iter()
        .map(|expr| (expr, "expected one Fe identifier"))
        .chain([
            ("ident([65, 66], 1, 0)", "identifier span out of bounds"),
            ("ident([65, 66], 0, 3)", "identifier span out of bounds"),
            (
                "field_name(field(type_of<(u8, bool)>(), 0))",
                "reflected field has no named identifier",
            ),
        ])
        .enumerate()
    {
        let source = format!(
            "use core::meta::{{Ident, ident, ident_of, field_name, field, type_of}}\n\
             const fn answer() -> Ident {{ {expr} }}\n"
        );
        let file = load_standalone(&mut db, &format!("bad_identifier_{index}"), &source);
        let outcome = eval(&db, file);
        assert!(
            matches!(&outcome, EvalOutcome::Failed(EvalFailure::Ctfe(
                CtfeError::InvalidOperation { message, .. }
            )) if message == expected),
            "{expr}: {outcome:?}",
        );
    }

    let runtime = load_standalone(
        &mut db,
        "identifier_runtime_escape",
        "use core::meta::{Ident, ident_of}\nfn escape() -> (Ident, u8) { (ident_of([65]), 0) }\n",
    );
    let diags = collect_file_diagnostics(&db, runtime);
    assert!(diags.contains("8-0137"), "{diags}");

    let forged = load_standalone(
        &mut db,
        "identifier_forgery",
        "use core::meta::Ident\nconst NAME: Ident = Ident { seal: true }\n",
    );
    let diags = collect_file_diagnostics(&db, forged);
    assert!(diags.contains("`seal` is not visible"), "{diags}");
}

fn write_package(dir: &Path, name: &str, deps: &[(&str, &str)], files: &[(&str, &str)]) -> Url {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let mut toml = format!("[ingot]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
    if !deps.is_empty() {
        toml.push_str("\n[dependencies]\n");
        for (dep_name, dep_path) in deps {
            toml.push_str(&format!("{dep_name} = {{ path = \"{dep_path}\" }}\n"));
        }
    }
    std::fs::write(dir.join("fe.toml"), toml).unwrap();
    for (rel, content) in files {
        if rel.ends_with(".fe") {
            assert_parses_cleanly(&format!("{name}/{rel}"), content);
        }
        let full = dir.join(rel);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(full, content).unwrap();
    }
    Url::from_directory_path(dir.canonicalize().unwrap()).unwrap()
}

#[test]
fn duplicate_generated_fills_fail_before_publication() {
    let template = r#"
use core::derive::Derive
use core::meta::{Code, Item, Type}
trait Label { DECLARATION }
struct Subject {}
struct Provider {}
impl Derive<trait Label> for Provider {
    const fn PHASE(_ ty: Type) -> Code<Item> {
        let first: Code<Item> = quote { FIRST }
        quote {
            ${first}
            SECOND
        }
    }
}
impl Label for Subject with (Provider)
CHECK
"#;
    let cases = [
        (
            "type Value",
            "interface",
            "type Value = bool",
            "type Value = u256",
            "duplicate definition of `Value`",
        ),
        (
            "shape Step",
            "interface",
            "shape Step = own u256",
            "shape Step = own bool",
            "duplicate definition of `Step`",
        ),
        (
            "const VALUE: u256 = 5",
            "derive",
            "const VALUE: u256 = 3",
            "const VALUE: u256 = 7",
            "duplicate definition of `VALUE`",
        ),
        (
            "const fn value() -> u256",
            "derive",
            "const fn value() -> u256 { 3 }",
            "const fn value() -> u256 { 7 }",
            "conflicting method implementations",
        ),
    ];
    for (declaration, phase, left, right, message) in cases {
        let mut db = new_db();
        let input = |first: &str, second: &str, check: &str| {
            template
                .replace("DECLARATION", declaration)
                .replace("PHASE", phase)
                .replace("FIRST", first)
                .replace("SECOND", second)
                .replace("CHECK", check)
        };
        for (first, second) in [(left, right), (right, left), (left, left)] {
            let text = input(first, second, "fn unrelated() -> u256 { false }");
            let file = load_standalone(&mut db, "duplicate_generated_member", &text);
            let error = prepare_file(&mut db, file)
                .expect_err("two contributions must not fill one declared member");
            let report = error.located(&db);
            assert!(report.contains(message), "{declaration}\n{report}");
            assert_eq!(report.matches("error[").count(), 2, "{report}");
            assert_eq!(report.matches("error[8-0000]").count(), 1, "{report}");
            assert!(
                report.contains(first) && report.contains(second),
                "{report}"
            );
            assert!(db.generation_inputs().is_empty(&db));
        }

        if declaration == "type Value" {
            let surplus = input(
                left,
                &format!("{right}\n            type Extra = bool\n            type Extra = u256"),
                "",
            );
            let file = load_standalone(&mut db, "duplicate_generated_member", &surplus);
            let error = prepare_file(&mut db, file).expect_err("the interface has invalid fills");
            let report = error.located(&db);
            assert!(report.contains(message), "{report}");
            assert_eq!(report.matches("error[6-0023]").count(), 2, "{report}");
            assert!(
                !report.contains("duplicate definition of `Extra`"),
                "{report}"
            );
        }

        for (fill, value, ty) in [(left, "3", "bool"), (right, "7", "u256")] {
            let check = match declaration {
                "type Value" => format!("fn actual(x: {ty}) -> <Subject as Label>::Value {{ x }}"),
                "const VALUE: u256 = 5" => {
                    "const fn actual() -> u256 { <Subject as Label>::VALUE }".to_string()
                }
                "const fn value() -> u256" => {
                    "const fn actual() -> u256 { <Subject as Label>::value() }".to_string()
                }
                _ => String::new(),
            };
            let repaired = format!(
                "{}\nstruct OtherSubject {{}}\nimpl Label for OtherSubject with (Provider)\n",
                input(fill, "", &check)
            );
            let file =
                prepare_and_check_standalone(&mut db, "duplicate_generated_member", &repaired);
            if declaration.starts_with("const") {
                assert_eq!(eval_const(&db, file, "actual"), value);
            }
        }
    }

    let dual_method = r#"
use core::derive::Derive
use core::meta::{Code, Item, Type}
trait Change { fn cell(mut? self) -> mut? u8 }
struct Subject { value: u8 }
struct Provider {}
impl Derive<trait Change> for Provider {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote {
            fn cell(self) -> ref u8 { ref self.value }
            fn cell(mut self) -> mut u8 { mut self.value }
        }
    }
}
impl Change for Subject with (Provider)
"#;
    prepare_and_check_standalone(&mut new_db(), "generated_dual_method", dual_method);
}

#[test]
fn a_member_conflict_preserves_independent_body_errors() {
    let source = r#"
use core::derive::Derive
use core::meta::{Code, Item, Type}
trait Label {
    fn value() -> u256
    fn check() -> u256
    const DEFAULT: u256 = 1
}
struct First {}
struct Second {}
struct FirstProvider {}
struct SecondProvider {}
impl Derive<trait Label> for FirstProvider {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote {
            fn value() -> u256 { 3 }
            fn value() -> u256 { 7 }
            fn check() -> u256 { false }
        }
    }
}
impl Derive<trait Label> for SecondProvider {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote {
            fn value() -> u256 { 5 }
            fn check() -> u256 { 9 }
            const DEFAULT: u256 = true
        }
    }
}
impl Label for First with (FirstProvider)
impl Label for Second with (SecondProvider)
fn independent() -> u256 { false }
"#;
    let mut db = new_db();
    let file = load_standalone(&mut db, "member_and_body_errors", source);
    let error = prepare_file(&mut db, file).expect_err("the first request repeats a method");
    let report = error.located(&db);
    assert_eq!(report.matches("error[6-0000]").count(), 1, "{report}");
    assert_eq!(report.matches("error[8-0000]").count(), 3, "{report}");
    assert!(report.contains("fn check() -> u256 { false }"), "{report}");
    assert!(report.contains("const DEFAULT: u256 = true"), "{report}");
    assert!(
        report.contains("fn independent() -> u256 { false }"),
        "{report}"
    );
    assert!(db.generation_inputs().is_empty(&db));
}

#[test]
fn a_generated_equation_cannot_replace_a_written_callable_output() {
    let source = r#"
use core::derive::Derive
use core::functional::Fn
use core::meta::{Code, Item, Type}
struct Subject {}
struct Writer {}
impl Derive<trait Fn(own u256) -> u256> for Writer {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote { type Out = u256 }
    }
    const fn derive(_ ty: Type) -> Code<Item> {
        quote { fn call(self, _ n: own u256) -> u256 { n + 1 } }
    }
}
impl Fn(own u256) -> u256 for Subject with (Writer)
fn actual() -> u256 { <Subject as Fn<(own u256,)>>::call(Subject {}, 9) }
"#;
    let mut db = new_db();
    for equation in ["type Out = u256", "type Out = bool"] {
        let text = source.replace("type Out = u256", equation);
        let file = load_standalone(&mut db, "fixed_callable_output", &text);
        let error = prepare_file(&mut db, file).expect_err("the arrow already defines Out");
        let report = error.located(&db);
        assert!(report.contains("duplicate definition of `Out`"), "{report}");
        assert!(report.contains("impl Fn(own u256) -> u256"), "{report}");
        assert!(report.contains(equation), "{report}");
        assert!(db.generation_inputs().is_empty(&db));
    }

    let written_only = source.replace(
        "    const fn interface(_ ty: Type) -> Code<Item> {\n        quote { type Out = u256 }\n    }\n",
        "",
    );
    prepare_and_check_standalone(&mut db, "fixed_callable_output", &written_only);
    let generated_only = source.replace("Fn(own u256) -> u256", "Fn<(own u256,)>");
    prepare_and_check_standalone(&mut db, "fixed_callable_output", &generated_only);
}

#[test]
fn eq_hash_default_written_derives_cover_structs_enums_tuples_and_generics() {
    let source = r#"use core::derive::Derive
use core::meta::{
    Arm, Code, Expr, Init, Item, Type,
    construct, construct_variant, empty, field, field_binding, field_count, field_type,
    is_enum, is_unit_variant, push_init, type_pat, variant, variant_count, variant_field,
    variant_field_count, variant_index, variant_pat,
}

pub trait EqVal {
    const fn eq_val(self, _ other: Self) -> bool
}

pub trait HashVal {
    const fn hash_val(self) -> u256
}

pub trait DefaultVal {
    const fn default_val() -> Self
}

impl EqVal for u256 {
    const fn eq_val(self, _ other: Self) -> bool { self == other }
}
impl EqVal for bool {
    const fn eq_val(self, _ other: Self) -> bool { self == other }
}
impl HashVal for u256 {
    const fn hash_val(self) -> u256 { self * 31 + 7 }
}
impl HashVal for bool {
    const fn hash_val(self) -> u256 { if self { 19 } else { 11 } }
}
impl DefaultVal for u256 {
    const fn default_val() -> Self { 0 }
}
impl DefaultVal for bool {
    const fn default_val() -> Self { false }
}

pub struct EqDerive {}
pub struct HashDerive {}
pub struct DefaultDerive {}

impl Derive<trait EqVal> for EqDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        if is_enum(ty) {
            var arms: Code<Arm> = empty<Arm>()
            var vi: usize = 0
            while vi < variant_count(ty) {
                let v = variant(ty, vi)
                let lhs = variant_pat(v, 0)
                let rhs = variant_pat(v, 1)
                var cmp: Code<Expr> = quote { true }
                var fi: usize = 0
                while fi < variant_field_count(v) {
                    let f = variant_field(v, fi)
                    let a = field_binding(f, 0)
                    let b = field_binding(f, 1)
                    cmp = quote { ${cmp} && ${a}.eq_val(${b}) }
                    fi = fi + 1
                }
                arms = quote(other) {
                    ${arms}
                    ${lhs} => match other {
                        ${rhs} => ${cmp}
                        _ => false
                    }
                }
                vi = vi + 1
            }
            quote {
                const fn eq_val(self, _ other: Self) -> bool {
                    match self { ${arms} }
                }
            }
        } else {
            let lhs = type_pat(ty, 0)
            let rhs = type_pat(ty, 1)
            var cmp: Code<Expr> = quote { true }
            var fi: usize = 0
            while fi < field_count(ty) {
                let f = field(ty, fi)
                let a = field_binding(f, 0)
                let b = field_binding(f, 1)
                cmp = quote { ${cmp} && ${a}.eq_val(${b}) }
                fi = fi + 1
            }
            quote {
                const fn eq_val(self, _ other: Self) -> bool {
                    let ${lhs} = self
                    let ${rhs} = other
                    ${cmp}
                }
            }
        }
    }
}

impl Derive<trait HashVal> for HashDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        if is_enum(ty) {
            var arms: Code<Arm> = empty<Arm>()
            var vi: usize = 0
            while vi < variant_count(ty) {
                let v = variant(ty, vi)
                let pat = variant_pat(v, 0)
                let tag: u256 = variant_index(v) as u256 + 1
                var acc: Code<Expr> = quote { ${tag} }
                var fi: usize = 0
                while fi < variant_field_count(v) {
                    let f = variant_field(v, fi)
                    let b = field_binding(f, 0)
                    acc = quote { (${acc} * 131) + ${b}.hash_val() }
                    fi = fi + 1
                }
                arms = quote {
                    ${arms}
                    ${pat} => ${acc}
                }
                vi = vi + 1
            }
            quote {
                const fn hash_val(self) -> u256 {
                    match self { ${arms} }
                }
            }
        } else {
            let pat = type_pat(ty, 0)
            var acc: Code<Expr> = quote { 17 }
            var fi: usize = 0
            while fi < field_count(ty) {
                let f = field(ty, fi)
                let b = field_binding(f, 0)
                acc = quote { (${acc} * 131) + ${b}.hash_val() }
                fi = fi + 1
            }
            quote {
                const fn hash_val(self) -> u256 {
                    let ${pat} = self
                    ${acc}
                }
            }
        }
    }
}

impl Derive<trait DefaultVal> for DefaultDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        if is_enum(ty) {
            let v = variant(ty, 0)
            var inits: Code<Init> = empty<Init>()
            if !is_unit_variant(v) {
                var fi: usize = 0
                while fi < variant_field_count(v) {
                    let ft = field_type(variant_field(v, fi))
                    inits = push_init(inits, quote { <${ft} as DefaultVal>::default_val() })
                    fi = fi + 1
                }
            }
            let body = construct_variant(v, inits)
            quote {
                const fn default_val() -> Self { ${body} }
            }
        } else {
            var inits: Code<Init> = empty<Init>()
            var fi: usize = 0
            while fi < field_count(ty) {
                let ft = field_type(field(ty, fi))
                inits = push_init(inits, quote { <${ft} as DefaultVal>::default_val() })
                fi = fi + 1
            }
            let body = construct(ty, inits)
            quote {
                const fn default_val() -> Self { ${body} }
            }
        }
    }
}

pub struct Pair<A, B> {
    pub a: A,
    pub b: B,
}

impl<A: EqVal, B: EqVal> EqVal for Pair<A, B> with (EqDerive)
impl<A: HashVal, B: HashVal> HashVal for Pair<A, B> with (HashDerive)
impl<A: DefaultVal, B: DefaultVal> DefaultVal for Pair<A, B> with (DefaultDerive)

pub enum Shape<T> {
    Empty,
    Tuple(T, bool),
    Record { tag: u256, item: T },
}

impl<T: EqVal> EqVal for Shape<T> with (EqDerive)
impl<T: HashVal> HashVal for Shape<T> with (HashDerive)
impl<T: DefaultVal> DefaultVal for Shape<T> with (DefaultDerive)

impl EqVal for () with (EqDerive)
impl<T: EqVal> EqVal for (T,) with (EqDerive)
impl<A: EqVal, B: EqVal> EqVal for (A, B) with (EqDerive)
impl DefaultVal for () with (DefaultDerive)
impl<T: DefaultVal> DefaultVal for (T,) with (DefaultDerive)
impl<A: DefaultVal, B: DefaultVal> DefaultVal for (A, B) with (DefaultDerive)

pub const fn check_all() -> bool {
    let p1 = Pair { a: 3, b: true }
    let p2 = Pair { a: 3, b: true }
    let p3 = Pair { a: 4, b: true }
    let pd = <Pair<u256, bool> as DefaultVal>::default_val()

    let e0 = <Shape<u256> as DefaultVal>::default_val()
    let e1 = Shape::Tuple(9, true)
    let e2 = Shape::Tuple(9, false)
    let e3 = Shape::Record { tag: 5, item: 9 }
    let e4 = Shape::Record { tag: 5, item: 9 }

    let u0 = <() as DefaultVal>::default_val()
    let s1 = <(u256,) as DefaultVal>::default_val()
    let t2 = <(u256, bool) as DefaultVal>::default_val()

    p1.eq_val(p2)
        && !p1.eq_val(p3)
        && p1.hash_val() == p2.hash_val()
        && p1.hash_val() != p3.hash_val()
        && pd.eq_val(Pair { a: 0, b: false })
        && e0.eq_val(Shape::Empty)
        && !e1.eq_val(e2)
        && e3.eq_val(e4)
        && e3.hash_val() == e4.hash_val()
        && e0.hash_val() != e1.hash_val()
        && u0.eq_val(())
        && s1.eq_val((0,))
        && t2.eq_val((0, false))
        && (7, true).eq_val((7, true))
        && !(7, true).eq_val((7, false))
}
"#;
    let mut db = new_db();
    let file = prepare_and_check_standalone(&mut db, "eq_hash_default", source);
    assert_eq!(eval_const(&db, file, "check_all"), "true");
}

#[test]
fn concrete_abi_encoding_checks_encoded_words_and_rejects_wrong_field_type() {
    let valid_source = r#"use core::derive::Derive
use core::meta::{
    Arm, Code, Expr, Item, Type,
    empty, field, field_binding, field_count, field_type, is_enum,
    type_pat, variant, variant_count, variant_field, variant_field_count, variant_index,
    variant_pat,
}

pub struct WordBuf {
    pub w0: u256,
    pub w1: u256,
    pub w2: u256,
    pub w3: u256,
    pub len: usize,
}
impl core::Copy for WordBuf {}

impl WordBuf {
    pub const fn new() -> Self {
        WordBuf { w0: 0, w1: 0, w2: 0, w3: 0, len: 0 }
    }

    pub const fn push(self, _ word: u256) -> Self {
        var next = self
        if next.len == 0 {
            next.w0 = word
        } else if next.len == 1 {
            next.w1 = word
        } else if next.len == 2 {
            next.w2 = word
        } else {
            next.w3 = word
        }
        next.len = next.len + 1
        next
    }
}

pub trait AbiWords {
    type Repr
    const fn encode_words(self, _ buf: WordBuf) -> WordBuf
}

impl AbiWords for u256 {
    type Repr = u256
    const fn encode_words(self, _ buf: WordBuf) -> WordBuf {
        buf.push(self)
    }
}

impl AbiWords for bool {
    type Repr = bool
    const fn encode_words(self, _ buf: WordBuf) -> WordBuf {
        buf.push(if self { 1 } else { 0 })
    }
}

pub struct AbiDerive {}

impl Derive<trait AbiWords> for AbiDerive {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote {
            type Repr = ${ty}
        }
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        if is_enum(ty) {
            var arms: Code<Arm> = empty<Arm>()
            var vi: usize = 0
            while vi < variant_count(ty) {
                let v = variant(ty, vi)
                let pat = variant_pat(v, 0)
                let disc: u256 = variant_index(v) as u256
                var step: Code<Expr> = quote(buf) { buf.push(${disc}) }
                var fi: usize = 0
                while fi < variant_field_count(v) {
                    let f = variant_field(v, fi)
                    let b = field_binding(f, 0)
                    step = quote(buf) { ${b}.encode_words(${step}) }
                    fi = fi + 1
                }
                arms = quote(buf) {
                    ${arms}
                    ${pat} => ${step}
                }
                vi = vi + 1
            }
            quote {
                const fn encode_words(self, _ buf: WordBuf) -> WordBuf {
                    match self { ${arms} }
                }
            }
        } else {
            let pat = type_pat(ty, 0)
            var step: Code<Expr> = quote(buf) { buf }
            var fi: usize = 0
            while fi < field_count(ty) {
                let f = field(ty, fi)
                let b = field_binding(f, 0)
                step = quote(buf) { ${b}.encode_words(${step}) }
                fi = fi + 1
            }
            quote {
                const fn encode_words(self, _ buf: WordBuf) -> WordBuf {
                    let ${pat} = self
                    ${step}
                }
            }
        }
    }
}

pub struct Transfer<T> {
    pub to: T,
    pub amount: u256,
    pub flag: bool,
}

impl<T: AbiWords> AbiWords for Transfer<T> with (AbiDerive)

pub enum Call {
    Ping,
    Move(u256, bool),
}

impl AbiWords for Call with (AbiDerive)
impl<A: AbiWords, B: AbiWords> AbiWords for (A, B) with (AbiDerive)

pub const fn check_encoded_words() -> bool {
    let t = Transfer { to: 11, amount: 22, flag: true }
    let b1 = t.encode_words(WordBuf::new())
    let b2 = Call::Move(77, false).encode_words(WordBuf::new())
    let b3 = (5, true).encode_words(WordBuf::new())

    b1.len == 3 && b1.w0 == 11 && b1.w1 == 22 && b1.w2 == 1
        && b2.len == 3 && b2.w0 == 1 && b2.w1 == 77 && b2.w2 == 0
        && b3.len == 2 && b3.w0 == 5 && b3.w1 == 1
}
"#;
    let mut db = new_db();
    let file = prepare_and_check_standalone(&mut db, "abi_words_ok", valid_source);
    assert_eq!(eval_const(&db, file, "check_encoded_words"), "true");

    // Wrong-field-type failure: a field type without AbiWords fails ordinary type checking.
    let bad_source = format!(
        "{valid_source}\nstruct Opaque {{ raw: u8 }}\nstruct Bad {{ x: Opaque }}\nimpl AbiWords for Bad with (AbiDerive)\n"
    );
    let mut bad_db = new_db();
    let bad_file = load_standalone(&mut bad_db, "abi_words_bad_field", &bad_source);
    prepare_file(&mut bad_db, bad_file).expect("generation should emit body for type check");
    let diags = collect_file_diagnostics(&bad_db, bad_file);
    assert!(
        !diags.is_empty(),
        "missing AbiWords bound on field type must fail ordinary conformance check"
    );
}

#[test]
fn nested_same_package_derives_match_across_both_declaration_orders() {
    let preamble = r#"use core::derive::Derive
use core::meta::{Code, Expr, Item, Type, field, field_count}

pub trait Weight {
    const fn weight(self) -> u256
}

impl Weight for u256 {
    const fn weight(self) -> u256 { self }
}

pub struct WeightDerive {}

impl Derive<trait Weight> for WeightDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        var expr: Code<Expr> = quote { 0 }
        var i: usize = 0
        while i < field_count(ty) {
            let f = field(ty, i)
            expr = quote { ${expr} + self.${f}.weight() }
            i = i + 1
        }
        quote {
            const fn weight(self) -> u256 { ${expr} }
        }
    }
}

pub struct Inner { pub x: u256, pub y: u256 }
pub struct Outer { pub inner: Inner, pub z: u256 }
"#;
    let check_fn = r#"
pub const fn total() -> u256 {
    Outer { inner: Inner { x: 10, y: 20 }, z: 12 }.weight()
}
"#;
    let inner_first = format!(
        "{preamble}\nimpl Weight for Inner with (WeightDerive)\nimpl Weight for Outer with (WeightDerive)\n{check_fn}"
    );
    let outer_first = format!(
        "{preamble}\nimpl Weight for Outer with (WeightDerive)\nimpl Weight for Inner with (WeightDerive)\n{check_fn}"
    );

    let mut db1 = new_db();
    let f1 = prepare_and_check_standalone(&mut db1, "nested_inner_first", &inner_first);
    let mut db2 = new_db();
    let f2 = prepare_and_check_standalone(&mut db2, "nested_outer_first", &outer_first);

    assert_eq!(eval_const(&db1, f1, "total"), "42");
    assert_eq!(eval_const(&db2, f2, "total"), "42");
}

#[test]
fn closed_interface_coherence_rejects_overlap_before_body_provider_runs_in_both_orders() {
    let preamble = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait Tag {
    const fn tag(self) -> u256
}

pub struct ExplodingDerive {}
pub struct ExplodingDeriveB {}

impl Derive<trait Tag> for ExplodingDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        let _boom: u256 = 1 / 0
        quote {
            const fn tag(self) -> u256 { 1 }
        }
    }
}

impl Derive<trait Tag> for ExplodingDeriveB {
    const fn derive(_ ty: Type) -> Code<Item> {
        var i: usize = 0
        while i < 100000000 {
            i = i + 1
        }
        quote {
            const fn tag(self) -> u256 { 2 }
        }
    }
}

pub struct Target {}
"#;
    let cases = [
        (
            "authored_before_derive",
            format!(
                "{preamble}\nimpl Tag for Target {{ const fn tag(self) -> u256 {{ 9 }} }}\nimpl Tag for Target with (ExplodingDerive)\n"
            ),
        ),
        (
            "derive_before_authored",
            format!(
                "{preamble}\nimpl Tag for Target with (ExplodingDerive)\nimpl Tag for Target {{ const fn tag(self) -> u256 {{ 9 }} }}\n"
            ),
        ),
        (
            "two_overlapping_derives",
            format!(
                "{preamble}\nimpl Tag for Target with (ExplodingDerive)\nimpl Tag for Target with (ExplodingDeriveB)\n"
            ),
        ),
    ];

    for (name, source) in cases {
        let mut db = new_db();
        let file = load_standalone(&mut db, name, &source);
        let err = prepare_file(&mut db, file)
            .expect_err("overlapping impls must be rejected before body provider evaluation");
        assert!(
            err.cause.contains("conflicting trait implementations"),
            "{name}: expected conflicting trait implementations diagnostic, got: {}",
            err.cause
        );
        assert!(
            !err.cause.contains("division by zero") && !err.cause.contains("step limit"),
            "{name}: body provider must not have been evaluated before coherence check, got: {}",
            err.cause
        );
        assert!(
            !err.related().is_empty(),
            "{name}: conflict diagnostic must include both impl locations, got: {err:?}"
        );
    }
}

#[test]
fn forwarding_provider_dispatches_through_written_trait_family_key() {
    let source = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, field_count}

pub trait Count {
    const fn count() -> usize
}

pub struct Base {}
pub struct Via<D> {}

impl Derive<trait Count> for Base {
    const fn derive(_ ty: Type) -> Code<Item> {
        let n = field_count(ty)
        quote {
            const fn count() -> usize { ${n} }
        }
    }
}

impl<P: * -> Constraint, D: Derive<P>> Derive<P> for Via<D> {
    const fn interface(_ ty: Type) -> Code<Item> {
        D::interface(ty)
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        D::derive(ty)
    }
}

pub struct Triple {
    pub a: u256,
    pub b: u256,
    pub c: u256,
}

impl Count for Triple with (Via<Base>)

pub const fn answer() -> usize {
    <Triple as Count>::count()
}
"#;
    let mut db = new_db();
    let file = prepare_and_check_standalone(&mut db, "forwarding_via", source);
    assert_eq!(eval_const(&db, file, "answer"), "3");
}

#[test]
fn stage_one_interface_is_consumed_by_returned_bodies_and_blocked_from_provider_probing() {
    let preamble = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, field_type, field}

pub trait Schema {
    type Repr
    const fn make_repr() -> Self::Repr
}

pub struct Pair { pub a: u256, pub b: u256 }
pub struct Inner { pub p: Pair }
pub struct Outer { pub inner: Inner }

pub struct InnerDerive {}
impl Derive<trait Schema> for InnerDerive {
    const fn interface(_ ty: Type) -> Code<Item> {
        let f0 = field_type(field(ty, 0))
        quote {
            type Repr = ${f0}
        }
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        quote {
            const fn make_repr() -> Self::Repr {
                Pair { a: 10, b: 32 }
            }
        }
    }
}

pub struct OuterDerive {}
impl Derive<trait Schema> for OuterDerive {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote {
            type Repr = (<Inner as Schema>::Repr, u256)
        }
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        quote {
            const fn make_repr() -> Self::Repr {
                (<Inner as Schema>::make_repr(), 7)
            }
        }
    }
}
"#;
    let check_fn = r#"
pub const fn answer() -> u256 {
    let (p, extra) = <Outer as Schema>::make_repr()
    p.a + p.b + extra
}
"#;

    for (name, headers) in [
        (
            "stage1_returned_inner_first",
            "impl Schema for Inner with (InnerDerive)\nimpl Schema for Outer with (OuterDerive)\n",
        ),
        (
            "stage1_returned_outer_first",
            "impl Schema for Outer with (OuterDerive)\nimpl Schema for Inner with (InnerDerive)\n",
        ),
    ] {
        let source = format!("{preamble}\n{headers}\n{check_fn}");
        let mut db = new_db();
        let file = prepare_and_check_standalone(&mut db, name, &source);
        assert_eq!(eval_const(&db, file, "answer"), "49");
    }

    // Authored Stage-2 provider code must NOT be able to demand-read or probe a
    // same-package sibling's Stage-1 interface in either declaration order.
    let probe_preamble = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, field_count, type_of}

pub trait Sibling {
    type Repr
}
pub trait Consumer {
    const fn value() -> usize
}
pub struct Pair { pub a: u256, pub b: u256 }
pub struct A {}
pub struct B {}

pub struct SiblingProv {}
impl Derive<trait Sibling> for SiblingProv {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote { type Repr = Pair }
    }
}

pub struct ProbingStage2Prov {}
impl Derive<trait Consumer> for ProbingStage2Prov {
    const fn derive(_ ty: Type) -> Code<Item> {
        let n = field_count(type_of<<A as Sibling>::Repr>())
        quote {
            const fn value() -> usize { ${n} }
        }
    }
}
"#;
    for (name, headers) in [
        (
            "stage2_probe_sibling_first",
            "impl Sibling for A with (SiblingProv)\nimpl Consumer for B with (ProbingStage2Prov)\n",
        ),
        (
            "stage2_probe_consumer_first",
            "impl Consumer for B with (ProbingStage2Prov)\nimpl Sibling for A with (SiblingProv)\n",
        ),
    ] {
        let source = format!("{probe_preamble}\n{headers}");
        let mut db = new_db();
        let file = load_standalone(&mut db, name, &source);
        let err = prepare_file(&mut db, file).expect_err(
            "Stage-2 authored provider must not read same-package sibling derived interface",
        );
        assert!(
            err.cause.contains("unfinished") && !err.related().is_empty(),
            "{name}: expected two-span pending sibling diagnostic, got cause={}, related={:?}",
            err.cause,
            err.related()
        );
    }

    // Stage-1 interface emitting a fn must be rejected.
    let bad_interface = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait Tr {
    const fn f() -> u256
}
pub struct Prov {}
impl Derive<trait Tr> for Prov {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote {
            const fn f() -> u256 { 1 }
        }
    }
}
pub struct S {}
impl Tr for S with (Prov)
"#;
    let mut bad_iface_db = new_db();
    let bad_iface_file = load_standalone(&mut bad_iface_db, "bad_stage1_fn", bad_interface);
    let err = prepare_file(&mut bad_iface_db, bad_iface_file)
        .expect_err("Stage-1 interface emitting fn must be rejected");
    assert!(
        err.cause.contains("interface")
            || err.cause.contains("associated type")
            || err.cause.contains("stage"),
        "unexpected Stage-1 boundary error: {}",
        err.cause
    );

    // Stage-2 derive emitting an associated type must be rejected.
    let bad_derive = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait Tr {
    type Out
}
pub struct Prov {}
impl Derive<trait Tr> for Prov {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote {
            type Out = u256
        }
    }
}
pub struct S {}
impl Tr for S with (Prov)
"#;
    let mut bad_derive_db = new_db();
    let bad_derive_file = load_standalone(&mut bad_derive_db, "bad_stage2_type", bad_derive);
    let err = prepare_file(&mut bad_derive_db, bad_derive_file)
        .expect_err("Stage-2 derive emitting associated type must be rejected");
    assert!(
        err.cause.contains("interface")
            || err.cause.contains("associated type")
            || err.cause.contains("derive"),
        "unexpected Stage-2 boundary error: {}",
        err.cause
    );
}

#[test]
fn multi_file_package_request_identity_survives_reorder_and_removal() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let pkg_url = write_package(
        &root.join("multi"),
        "multi",
        &[],
        &[
            (
                "src/lib.fe",
                r#"use core::derive::Derive
use core::meta::{Code, Item, Type, field_count}

pub trait Fields {
    type SelfTy
    const fn fields() -> usize
}

pub struct FieldsProv {}

impl Derive<trait Fields> for FieldsProv {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote { type SelfTy = ${ty} }
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        let n = field_count(ty)
        quote {
            const fn fields() -> usize { ${n} }
        }
    }
}

pub const fn total_all() -> usize {
    <alpha::One as Fields>::fields()
        + <alpha::Two as Fields>::fields()
        + <beta::Three as Fields>::fields()
        + <beta::Four as Fields>::fields()
}
"#,
            ),
            (
                "src/alpha.fe",
                r#"use ingot::{Fields, FieldsProv}

pub struct One { pub a: u256 }
pub struct Two { pub a: u256, pub b: u256 }

impl Fields for One with (FieldsProv)
impl Fields for Two with (FieldsProv)
"#,
            ),
            (
                "src/beta.fe",
                r#"use ingot::{Fields, FieldsProv}

pub struct Three { pub a: u256, pub b: u256, pub c: u256 }
pub struct Four { pub a: u256, pub b: u256, pub c: u256, pub d: u256 }

impl Fields for Three with (FieldsProv)
impl Fields for Four with (FieldsProv)
"#,
            ),
        ],
    );

    let mut db = new_db();
    assert!(!init_ingot(&mut db, &pkg_url));
    prepare_ingots(&mut db, std::slice::from_ref(&pkg_url))
        .unwrap_or_else(|err| panic!("initial multi-file prepare failed: {}", err.located(&db)));
    assert!(collect_ingot_diagnostics(&db, &pkg_url).is_empty());

    let lib_url = pkg_url.join("src/lib.fe").unwrap();
    let alpha_url = pkg_url.join("src/alpha.fe").unwrap();
    let beta_url = pkg_url.join("src/beta.fe").unwrap();
    let lib_file = db.workspace().get(&db, &lib_url).unwrap();
    assert_eq!(eval_const(&db, lib_file, "total_all"), "10");

    // Reorder headers in alpha.fe and remove one header from beta.fe in place.
    db.workspace().update(
        &mut db,
        alpha_url,
        r#"use ingot::{Fields, FieldsProv}

pub struct Two { pub a: u256, pub b: u256 }
pub struct One { pub a: u256 }

impl Fields for Two with (FieldsProv)
impl Fields for One with (FieldsProv)
"#
        .to_string(),
    );
    db.workspace().update(
        &mut db,
        beta_url,
        r#"use ingot::{Fields, FieldsProv}

pub struct Three { pub a: u256, pub b: u256, pub c: u256 }
pub struct Four { pub a: u256, pub b: u256, pub c: u256, pub d: u256 }

impl Fields for Three with (FieldsProv)
"#
        .to_string(),
    );
    db.workspace().update(
        &mut db,
        lib_url.clone(),
        r#"use core::derive::Derive
use core::meta::{Code, Item, Type, field_count}

pub trait Fields {
    type SelfTy
    const fn fields() -> usize
}

pub struct FieldsProv {}

impl Derive<trait Fields> for FieldsProv {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote { type SelfTy = ${ty} }
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        let n = field_count(ty)
        quote {
            const fn fields() -> usize { ${n} }
        }
    }
}

pub const fn total_remaining() -> usize {
    <alpha::One as Fields>::fields()
        + <alpha::Two as Fields>::fields()
        + <beta::Three as Fields>::fields()
}
"#
        .to_string(),
    );

    prepare_ingots(&mut db, std::slice::from_ref(&pkg_url)).unwrap_or_else(|err| {
        panic!(
            "incremental multi-file prepare failed: {}",
            err.located(&db)
        )
    });
    assert!(collect_ingot_diagnostics(&db, &pkg_url).is_empty());
    let lib_file = db.workspace().get(&db, &lib_url).unwrap();
    assert_eq!(eval_const(&db, lib_file, "total_remaining"), "6");
}

/// A module whose only generated member comes from a provider in another
/// module reads the linked scope graph; without it, the lowered graph. Edits
/// move the module between the two while its own names keep resolving.
#[test]
fn a_module_switches_between_linked_and_lowered_scope_graphs_across_edits() {
    let with_header = r#"use ingot::{Fields, FieldsProv}

pub struct Three { pub a: u256, pub b: u256, pub c: u256 }

impl Fields for Three with (FieldsProv)

const fn local() -> usize { 10 }

pub const fn beta_total() -> usize {
    <Three as Fields>::fields() + local()
}
"#;
    let without_header = r#"pub struct Three { pub a: u256, pub b: u256, pub c: u256 }

const fn local() -> usize { 10 }

pub const fn beta_total() -> usize {
    local()
}
"#;
    let temp = tempfile::tempdir().unwrap();
    let pkg_url = write_package(
        &temp.path().join("switch"),
        "switch",
        &[],
        &[
            (
                "src/lib.fe",
                r#"use core::derive::Derive
use core::meta::{Code, Item, Type, field_count}

pub trait Fields {
    type SelfTy
    const fn fields() -> usize
}

pub struct FieldsProv {}

impl Derive<trait Fields> for FieldsProv {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote { type SelfTy = ${ty} }
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        let n = field_count(ty)
        quote {
            const fn fields() -> usize { ${n} }
        }
    }
}
"#,
            ),
            (
                "src/alpha.fe",
                r#"use ingot::{Fields, FieldsProv}

pub struct One { pub a: u256 }

impl Fields for One with (FieldsProv)
"#,
            ),
            ("src/beta.fe", with_header),
        ],
    );

    let mut db = new_db();
    assert!(!init_ingot(&mut db, &pkg_url));
    prepare_ingots(&mut db, std::slice::from_ref(&pkg_url))
        .unwrap_or_else(|err| panic!("initial prepare failed: {}", err.located(&db)));
    assert!(collect_ingot_diagnostics(&db, &pkg_url).is_empty());
    let beta_url = pkg_url.join("src/beta.fe").unwrap();
    let beta_file = db.workspace().get(&db, &beta_url).unwrap();
    assert_eq!(eval_const(&db, beta_file, "beta_total"), "13");

    for (source, expected) in [(without_header, "10"), (with_header, "13")] {
        db.workspace()
            .update(&mut db, beta_url.clone(), source.to_string());
        prepare_ingots(&mut db, std::slice::from_ref(&pkg_url))
            .unwrap_or_else(|err| panic!("prepare after an edit failed: {}", err.located(&db)));
        assert!(collect_ingot_diagnostics(&db, &pkg_url).is_empty());
        let beta_file = db.workspace().get(&db, &beta_url).unwrap();
        assert_eq!(eval_const(&db, beta_file, "beta_total"), expected);
    }
}

#[test]
fn bumpers_reject_requires_override_and_demanded_pending_sibling_reads_with_two_spans() {
    // Bumper 1: overriding `requires` is rejected at its definition, advising written `where`.
    let requires_source = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, Where, empty}

pub trait Tr {
    const fn tag() -> u256
}
pub struct Prov {}
impl Derive<trait Tr> for Prov {
    const fn requires(_ ty: Type) -> Code<Where> {
        let _bad: u256 = false
        empty<Where>()
    }
    const fn derive(_ ty: Type) -> Code<Item> {
        quote {
            const fn tag() -> u256 { 1 }
        }
    }
}
pub struct S {}
impl Tr for S with (Prov)
"#;
    let mut db1 = new_db();
    let f1 = load_standalone(&mut db1, "bumper_requires", requires_source);
    let err1: GenerationError =
        prepare_file(&mut db1, f1).expect_err("overriding Derive::requires must be rejected");
    assert!(
        err1.cause.contains("requires") && err1.cause.contains("where"),
        "expected requires override message advising written where, got: {}",
        err1.cause
    );

    let reported = err1.located(&db1);
    assert_eq!(reported.matches("error[6-0043]").count(), 1, "{reported}");
    assert_eq!(reported.matches("error[8-0000]").count(), 1, "{reported}");

    // Bumper 2: Stage-1 demanding to read unfinished sibling derive interface reports two spans.
    let pending_iface_source = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, field_count, type_of}

pub trait First {
    type Rep
}
pub trait Second {
    type Out
}
pub struct Pair { pub a: u256, pub b: u256 }
pub struct A {}
pub struct B {}

pub struct FirstProv {}
impl Derive<trait First> for FirstProv {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote {
            type Rep = Pair
        }
    }
}

pub struct SecondProv {}
impl Derive<trait Second> for SecondProv {
    const fn interface(_ ty: Type) -> Code<Item> {
        let _n = field_count(type_of<<A as First>::Rep>())
        quote {
            type Out = u256
        }
    }
}

impl First for A with (FirstProv)
impl Second for B with (SecondProv)
"#;
    let mut db2 = new_db();
    let f2 = load_standalone(&mut db2, "bumper_pending_iface", pending_iface_source);
    let err2 = prepare_file(&mut db2, f2)
        .expect_err("Stage-1 reading unfinished sibling derive interface must reject");
    assert!(
        err2.cause.contains("unfinished") && !err2.related().is_empty(),
        "expected two-span pending sibling error, got cause={}, related={:?}",
        err2.cause,
        err2.related()
    );

    // Bumper 3: Stage-2 demanding to read unfinished sibling derive body const reports two spans.
    let pending_body_source = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait Tag {
    const TAG: u256 = 99
}
pub struct A {}
pub struct B {}
pub struct TagA {}
pub struct TagB {}

impl Derive<trait Tag> for TagA {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote {
            const TAG: u256 = 7
        }
    }
}

impl Derive<trait Tag> for TagB {
    const fn derive(_ ty: Type) -> Code<Item> {
        let v = <A as Tag>::TAG
        quote {
            const TAG: u256 = ${v}
        }
    }
}

impl Tag for A with (TagA)
impl Tag for B with (TagB)
"#;
    let mut db3 = new_db();
    let f3 = load_standalone(&mut db3, "bumper_pending_body", pending_body_source);
    let err3 = prepare_file(&mut db3, f3)
        .expect_err("Stage-2 reading unfinished sibling derive body const must reject");
    assert!(
        err3.cause.contains("ungenerated") && !err3.related().is_empty(),
        "expected two-span DeclaredOnly error, got cause={}, related={:?}",
        err3.cause,
        err3.related()
    );
}

#[test]
fn separate_package_provider_authorization_private_fields_and_transitive_seal() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let base_url = write_package(
        &root.join("base"),
        "base",
        &[],
        &[(
            "src/lib.fe",
            r#"use core::derive::Derive
use core::meta::{Code, Item, Type, field_count}

pub trait BaseInfo {
    type Repr
    const COUNT: usize
}

pub struct BasePair {
    pub x: u256,
    pub y: u256,
}

pub struct BaseProv {}

impl Derive<trait BaseInfo> for BaseProv {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote {
            type Repr = BasePair
        }
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        let n = field_count(ty)
        quote {
            const COUNT: usize = ${n}
        }
    }
}

pub struct SecretBox {
    hidden: u256,
    pub shown: u256,
}

impl BaseInfo for BasePair with (BaseProv)
"#,
        )],
    );

    let provider_url = write_package(
        &root.join("provider"),
        "provider",
        &[("base", "../base")],
        &[(
            "src/lib.fe",
            r#"use core::derive::Derive
use core::meta::{Code, Item, Type, field_count, type_of}

const fn private_offset() -> u256 { 100 }

pub trait Summary {
    type Seen
    const fn summary() -> u256
}

pub struct SummaryProv {}

impl Derive<trait Summary> for SummaryProv {
    const fn interface(_ ty: Type) -> Code<Item> {
        // Sealed dependency `base::BasePair`'s derived interface and const are available in Stage 1.
        let _sealed_n = field_count(type_of<<base::BasePair as base::BaseInfo>::Repr>())
        quote {
            type Seen = ${ty}
        }
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        let n: u256 = field_count(ty) as u256
        let base_n: u256 = <base::BasePair as base::BaseInfo>::COUNT as u256
        quote {
            const fn summary() -> u256 {
                private_offset() + ${n} + ${base_n}
            }
        }
    }
}

pub struct InspectForeignProv {}

impl Derive<trait Summary> for InspectForeignProv {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote {
            type Seen = ${ty}
        }
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        // Opening a foreign struct with private fields must fail authorization.
        let n: u256 = field_count(type_of<base::SecretBox>()) as u256
        quote {
            const fn summary() -> u256 { ${n} }
        }
    }
}
"#,
        )],
    );

    let app_url = write_package(
        &root.join("app"),
        "app",
        &[("base", "../base"), ("provider", "../provider")],
        &[(
            "src/lib.fe",
            r#"use provider::{Summary, SummaryProv}

pub struct Local {
    pub a: u256,
    pub b: u256,
    pub c: u256,
}

impl Summary for Local with (SummaryProv)

pub const fn check_summary() -> u256 {
    <Local as Summary>::summary()
}
"#,
        )],
    );

    let mut db = new_db();
    assert!(!init_ingot(&mut db, &app_url));
    prepare_ingots(&mut db, std::slice::from_ref(&app_url))
        .unwrap_or_else(|err| panic!("cross-package preparation failed: {}", err.located(&db)));

    for url in [&base_url, &provider_url, &app_url] {
        let diags = collect_ingot_diagnostics(&db, url);
        assert!(diags.is_empty(), "diagnostics in {url}:\n{diags}");
    }

    let app_lib = db
        .workspace()
        .get(&db, &app_url.join("src/lib.fe").unwrap())
        .unwrap();
    // 100 (private provider helper) + 3 (Local fields) + 2 (sealed base::BasePair COUNT) = 105
    assert_eq!(eval_const(&db, app_lib, "check_summary"), "105");

    // Unauthorized foreign private field inspection must fail.
    let bad_app_url = write_package(
        &root.join("bad_app"),
        "bad_app",
        &[("base", "../base"), ("provider", "../provider")],
        &[(
            "src/lib.fe",
            r#"use provider::{Summary, InspectForeignProv}

pub struct Other { pub a: u256 }

impl Summary for Other with (InspectForeignProv)
"#,
        )],
    );
    let mut bad_db = new_db();
    assert!(!init_ingot(&mut bad_db, &bad_app_url));
    let err = prepare_ingots(&mut bad_db, std::slice::from_ref(&bad_app_url))
        .expect_err("reflecting private fields of a foreign package struct must fail");
    assert!(
        err.cause.contains("private")
            || err.cause.contains("visible")
            || err.cause.contains("reflect"),
        "unexpected unauthorized reflection error: {}",
        err.cause
    );
}

#[test]
fn prepare_twice_after_edits_and_quote_named_identifiers_stay_clean() {
    let v1 = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, field_count}

pub struct quote {
    pub quote: u256,
}

pub const fn use_quote_name(_ n: u256) -> u256 {
    let q = quote { quote: n + 1 }
    q.quote
}

pub trait Arity {
    const fn arity() -> usize
}

pub struct ArityDerive {}

impl Derive<trait Arity> for ArityDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        let n = field_count(ty)
        quote {
            const fn arity() -> usize { ${n} }
        }
    }
}

pub struct Data {
    pub a: u256,
    pub b: u256,
}

impl Arity for Data with (ArityDerive)

pub const fn answer() -> u256 {
    (<Data as Arity>::arity() as u256) + use_quote_name(9)
}
"#;
    let v2 = v1.replace(
        "    pub b: u256,\n}",
        "    pub b: u256,\n    pub c: u256,\n    pub d: u256,\n}",
    );

    let mut db = new_db();
    let url = Url::parse("file:///written-derive-test/edit_cycle.fe").unwrap();
    let file = db
        .workspace()
        .touch(&mut db, url.clone(), Some(v1.to_owned()));
    prepare_file(&mut db, file).unwrap();
    assert!(collect_file_diagnostics(&db, file).is_empty());
    assert_eq!(eval_const(&db, file, "answer"), "12");

    // Edit in-place in the same DriverDataBase and prepare again.
    let file = db.workspace().update(&mut db, url, v2);
    prepare_file(&mut db, file).unwrap();
    assert!(collect_file_diagnostics(&db, file).is_empty());
    assert_eq!(eval_const(&db, file, "answer"), "14");
}

#[test]
fn runtime_escape_of_code_or_type_including_const_fn_called_at_runtime_is_rejected() {
    let source = r#"use core::meta::{Code, Expr, Type, type_of}

const fn make_expr() -> Code<Expr> {
    quote { 1 }
}

const fn hidden_quote(_ x: u256) -> u256 {
    let _c: Code<Expr> = quote { 1 }
    x + 1
}

pub fn runtime_caller() -> u256 {
    let _t: Type = type_of<u256>()
    let _e: Code<Expr> = make_expr()
    hidden_quote(2)
}

pub fn runtime_return() -> Type { type_of<u256>() }
"#;
    let mut db = new_db();
    let file = load_standalone(&mut db, "runtime_escape", source);
    assert!(
        !prepare_file(&mut db, file).expect("no derive requests in runtime_escape"),
        "runtime_escape has no derive requests"
    );
    let diags = collect_file_diagnostics(&db, file);
    assert!(
        !diags.contains("1-0001"),
        "runtime_escape must fail semantically, not with a parse error:\n{diags}"
    );
    assert!(
        diags.matches("error[8-0137]").count() == 5,
        "expected one phase error for each of four expressions and the return type:\n{diags}"
    );
}

#[test]
fn stage2_provider_cannot_probe_sibling_impl_availability_via_trait_bound() {
    let preamble = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait Sibling {
    type Repr
}
pub trait Consumer {
    const fn value() -> u256
}
pub struct Pair { pub a: u256, pub b: u256 }
pub struct A {}
pub struct B {}

pub struct SiblingProv {}
impl Derive<trait Sibling> for SiblingProv {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote { type Repr = Pair }
    }
}

const fn probe_repr<T: Sibling<Repr = Pair>>() -> u256 { 1 }

pub struct ProbeBoundProv {}
impl Derive<trait Consumer> for ProbeBoundProv {
    const fn derive(_ ty: Type) -> Code<Item> {
        let v = probe_repr<A>()
        quote {
            const fn value() -> u256 { ${v} }
        }
    }
}
"#;
    for (name, headers) in [
        (
            "stage2_bound_probe_sibling_first",
            "impl Sibling for A with (SiblingProv)\nimpl Consumer for B with (ProbeBoundProv)\n",
        ),
        (
            "stage2_bound_probe_consumer_first",
            "impl Consumer for B with (ProbeBoundProv)\nimpl Sibling for A with (SiblingProv)\n",
        ),
    ] {
        let source = format!("{preamble}\n{headers}");
        let mut db = new_db();
        let file = load_standalone(&mut db, name, &source);
        assert!(
            prepare_file(&mut db, file).is_err(),
            "{name}: Stage-2 provider must not probe sibling impl availability via trait bound"
        );
    }
}

#[test]
fn eq_and_ord_coherence_accepts_both_orders_and_rejects_missing_supertrait_before_body_eval() {
    let preamble = r#"use core::derive::Derive
use core::meta::{Code, Expr, Item, Type, field, field_count}

pub trait EqVal {
    const fn eq_val(self, _ other: Self) -> bool
}

pub trait OrdVal: EqVal {
    const fn cmp_val(self, _ other: Self) -> u256
}

impl EqVal for u256 {
    const fn eq_val(self, _ other: Self) -> bool { self == other }
}
impl OrdVal for u256 {
    const fn cmp_val(self, _ other: Self) -> u256 {
        if self < other { 0 } else if self == other { 1 } else { 2 }
    }
}

pub struct EqDerive {}
impl Derive<trait EqVal> for EqDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        var cmp: Code<Expr> = quote { true }
        var i: usize = 0
        while i < field_count(ty) {
            let f = field(ty, i)
            cmp = quote(other) { ${cmp} && self.${f}.eq_val(other.${f}) }
            i = i + 1
        }
        quote {
            const fn eq_val(self, _ other: Self) -> bool { ${cmp} }
        }
    }
}

pub struct OrdDerive {}
impl Derive<trait OrdVal> for OrdDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        let f0 = field(ty, 0)
        quote {
            const fn cmp_val(self, _ other: Self) -> u256 {
                if self.eq_val(other) { 1 } else { self.${f0}.cmp_val(other.${f0}) }
            }
        }
    }
}

pub struct ExplodingOrdDerive {}
impl Derive<trait OrdVal> for ExplodingOrdDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        let _boom: u256 = 1 / 0
        quote {
            const fn cmp_val(self, _ other: Self) -> u256 { 1 }
        }
    }
}

pub struct Score { pub a: u256, pub b: u256 }
"#;
    let check_fn = r#"
pub const fn check_ord() -> bool {
    let s1 = Score { a: 2, b: 5 }
    let s2 = Score { a: 2, b: 5 }
    let s3 = Score { a: 9, b: 1 }
    s1.cmp_val(s2) == 1 && s1.cmp_val(s3) == 0
}
"#;
    for (name, headers) in [
        (
            "eq_before_ord",
            "impl EqVal for Score with (EqDerive)\nimpl OrdVal for Score with (OrdDerive)\n",
        ),
        (
            "ord_before_eq",
            "impl OrdVal for Score with (OrdDerive)\nimpl EqVal for Score with (EqDerive)\n",
        ),
    ] {
        let source = format!("{preamble}\n{headers}\n{check_fn}");
        let mut db = new_db();
        let file = prepare_and_check_standalone(&mut db, name, &source);
        assert_eq!(eval_const(&db, file, "check_ord"), "true");
    }

    // Without EqVal, Stage::ClosedInterface supertrait check rejects OrdVal BEFORE
    // ExplodingOrdDerive::derive is ever evaluated.
    let missing_super = format!("{preamble}\nimpl OrdVal for Score with (ExplodingOrdDerive)\n");
    let mut bad_db = new_db();
    let bad_file = load_standalone(&mut bad_db, "ord_missing_eq", &missing_super);
    let err = prepare_file(&mut bad_db, bad_file)
        .expect_err("missing EqVal supertrait must reject before body provider runs");
    assert!(
        !err.cause.contains("division by zero"),
        "Ord body provider must not run when Eq supertrait is missing: {}",
        err.cause
    );
}

#[test]
fn hygienic_alpha_renaming_and_unsafe_contributor_trust_follow_package_authority() {
    // Hygienic alpha-renaming prevents local variable capture between provider and splice.
    let hygiene_source = r#"use core::derive::Derive
use core::meta::{Code, Expr, Item, Type, field, field_count}

pub trait Acc {
    const fn compute(self, _ acc: u256) -> u256
}

pub struct AccDerive {}

impl Derive<trait Acc> for AccDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        var expr: Code<Expr> = quote(acc) { acc }
        var i: usize = 0
        while i < field_count(ty) {
            let f = field(ty, i)
            expr = quote(acc) {
                {
                    let tmp: u256 = self.${f}
                    (${expr}) + tmp
                }
            }
            i = i + 1
        }
        quote {
            const fn compute(self, _ acc: u256) -> u256 {
                let tmp: u256 = 999
                let _ = tmp
                ${expr}
            }
        }
    }
}

pub struct Pair { pub acc: u256, pub b: u256 }
impl Acc for Pair with (AccDerive)

pub const fn check_hygiene() -> u256 {
    Pair { acc: 10, b: 20 }.compute(5)
}
"#;
    let mut hygiene_db = new_db();
    let hygiene_file =
        prepare_and_check_standalone(&mut hygiene_db, "hygiene_alpha", hygiene_source);
    assert_eq!(eval_const(&hygiene_db, hygiene_file, "check_hygiene"), "35");

    // Unsafe code written by a dependency derive provider requires `allow_unsafe = true`
    // in the root package's fe.toml.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let _vendor_url = write_package(
        &root.join("vendor"),
        "vendor",
        &[],
        &[(
            "src/lib.fe",
            r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

unsafe fn raw_op() -> u256 { 7 }

pub trait UnsafeTag {
    fn tag(self) -> u256
}

pub struct UnsafeProv {}

impl Derive<trait UnsafeTag> for UnsafeProv {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote {
            fn tag(self) -> u256 {
                unsafe { raw_op() }
            }
        }
    }
}
"#,
        )],
    );

    let app_source = r#"use vendor::{UnsafeTag, UnsafeProv}

pub struct Item {}
impl UnsafeTag for Item with (UnsafeProv)

pub fn run(x: Item) -> u256 {
    x.tag()
}
"#;

    let untrusted_dir = root.join("app_untrusted");
    let untrusted_url = write_package(
        &untrusted_dir,
        "app_untrusted",
        &[("vendor", "../vendor")],
        &[("src/lib.fe", app_source)],
    );
    let mut untrusted_db = new_db();
    assert!(!init_ingot(&mut untrusted_db, &untrusted_url));
    prepare_ingots(&mut untrusted_db, std::slice::from_ref(&untrusted_url))
        .expect("untrusted app should generate body for semantic trust audit");
    let untrusted_diags = collect_ingot_diagnostics(&untrusted_db, &untrusted_url);
    assert!(
        untrusted_diags.contains("16-0015") || untrusted_diags.contains("allow_unsafe"),
        "expected untrusted unsafe contributor diagnostic 16-0015, got:\n{untrusted_diags}"
    );

    let trusted_dir = root.join("app_trusted");
    std::fs::create_dir_all(trusted_dir.join("src")).unwrap();
    std::fs::write(
        trusted_dir.join("fe.toml"),
        "[ingot]\nname = \"app_trusted\"\nversion = \"0.1.0\"\n\n[dependencies]\nvendor = { path = \"../vendor\", allow_unsafe = true }\n",
    )
    .unwrap();
    std::fs::write(trusted_dir.join("src/lib.fe"), app_source).unwrap();
    let trusted_url = Url::from_directory_path(trusted_dir.canonicalize().unwrap()).unwrap();
    let mut trusted_db = new_db();
    assert!(!init_ingot(&mut trusted_db, &trusted_url));
    prepare_ingots(&mut trusted_db, std::slice::from_ref(&trusted_url))
        .expect("trusted app should prepare cleanly");
    let trusted_diags = collect_ingot_diagnostics(&trusted_db, &trusted_url);
    assert!(
        trusted_diags.is_empty(),
        "trusted dependency with allow_unsafe = true should pass cleanly:\n{trusted_diags}"
    );
}

#[test]
fn divergent_associated_type_in_generated_interface_matches_authored_impl() {
    let authored_source = r#"
pub struct Wrap<T> { pub x: T }
pub trait Grow {
    type Out
}

impl<T> Grow for Wrap<T> {
    type Out = <Wrap<Wrap<T>> as Grow>::Out
}
impl<T> UnknownTrait for Wrap<T> {}

pub fn use_out(_ x: <Wrap<u8> as Grow>::Out) {}
"#;
    let mut authored_db = new_db();
    let authored_file = load_standalone(&mut authored_db, "divergent_authored", authored_source);
    let authored_diags = collect_file_diagnostics(&authored_db, authored_file);
    assert!(
        authored_diags.contains("type normalization limit exceeded"),
        "authored divergent impl must report type normalization limit exceeded:\n{authored_diags}"
    );
    assert_eq!(authored_diags.matches("error[2-0002]").count(), 1);

    let generated_source = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub struct Wrap<T> { pub x: T }
pub trait Grow {
    type Out
    const fn tag() -> u256
}

pub struct DivergentProv {}

impl Derive<trait Grow> for DivergentProv {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote {
            type Out = <Wrap<Self> as Grow>::Out
        }
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        let _boom: u256 = 1 / 0
        quote {
            const fn tag() -> u256 { 1 }
        }
    }
}

impl<T> Grow for Wrap<T> with (DivergentProv)
impl<T> UnknownTrait for Wrap<T> {}

pub fn use_out(_ x: <Wrap<u8> as Grow>::Out) {}
"#;
    let mut gen_db = new_db();
    let gen_file = load_standalone(&mut gen_db, "divergent_generated", generated_source);
    let err = prepare_file(&mut gen_db, gen_file)
        .expect_err("divergent generated Stage-1 associated type must reject in ClosedInterface");
    let errors = err.located(&gen_db);
    assert!(
        errors.contains("type normalization limit exceeded"),
        "generated divergent impl must report type normalization limit exceeded, got:\n{}",
        errors
    );
    assert!(
        !errors.contains("division by zero"),
        "Stage-2 body provider must not run after divergent Stage-1 interface error:\n{}",
        errors
    );
    assert_eq!(errors.matches("error[2-0002]").count(), 1, "{errors}");
    assert_eq!(errors.matches("error[3-0058]").count(), 1, "{errors}");
}

#[test]
fn derives_report_independent_target_and_provider_lookup_failures() {
    let source = "pub struct Subject {}\nimpl MissingTrait for Subject with (MissingProvider)\n";
    let mut db = new_db();
    let file = load_standalone(&mut db, "invalid_derive_header", source);
    let error = prepare_file(&mut db, file).expect_err("both names are unbound");
    assert_eq!(error.individual_errors().count(), 2);
    let errors = error.located(&db);
    assert_eq!(errors.matches("error[2-0002]").count(), 2, "{errors}");
    for (name, location) in [("MissingTrait", "2:6"), ("MissingProvider", "2:37")] {
        let message = format!("error[2-0002]: `{name}` is not found");
        assert!(errors.lines().any(|line| line == message), "{errors}");
        assert!(
            errors.contains(&format!("invalid_derive_header.fe:{location}")),
            "{errors}"
        );
    }
}

#[test]
fn failed_provider_lookup_preserves_written_header_checks() {
    let cases = [
        (
            "private_trait",
            "mod group { trait Hidden {} }\nstruct Subject {}",
            "impl group::Hidden for Subject",
            "`Hidden` is not visible",
        ),
        (
            "wrong_trait_domain",
            "struct NotTrait {}\nstruct Subject {}",
            "impl NotTrait for Subject",
            "expected trait item here",
        ),
        (
            "receiver",
            "trait Family {}",
            "impl Family for MissingReceiver",
            "`MissingReceiver` is not found",
        ),
        (
            "trait_argument",
            "trait Family<T> {}\nstruct Subject {}",
            "impl Family<MissingArgument> for Subject",
            "`MissingArgument` is not found",
        ),
        (
            "bound",
            "trait Family {}\nstruct Subject<T> { value: T }",
            "impl<T: MissingBound> Family for Subject<T>",
            "`MissingBound` is not found",
        ),
        (
            "where_bound",
            "trait Family {}\nstruct Subject<T> { value: T }",
            "impl<T> Family for Subject<T> where T: MissingWhereBound",
            "`MissingWhereBound` is not found",
        ),
        (
            "associated_binding",
            "trait Family { type Output = u256 }\nstruct Subject {}",
            "impl Family<Output = u256> for Subject",
            "associated type bindings are not allowed in an impl header",
        ),
    ];
    let mut db = new_db();
    for (label, declarations, header, message) in cases {
        let written_source = format!("{declarations}\n{header} {{}}\n");
        let written = load_standalone(&mut db, &format!("written_{label}"), &written_source);
        let ordinary = collect_file_diagnostics(&db, written);
        let diagnostic = ordinary
            .lines()
            .find(|line| line.starts_with("error[") && line.contains(message))
            .unwrap_or_else(|| panic!("missing written {label} control: {ordinary}"));

        let derive_source = if let Some((head, bounds)) = header.split_once(" where ") {
            format!("{declarations}\n{head} with (MissingProvider) where {bounds}\n")
        } else {
            format!("{declarations}\n{header} with (MissingProvider)\n")
        };
        let derived = load_standalone(&mut db, label, &derive_source);
        let error = prepare_file(&mut db, derived).expect_err("provider lookup must fail");
        let reported = error.located(&db);
        assert_eq!(
            reported.matches(diagnostic).count(),
            1,
            "{label}: {reported}"
        );
        assert_eq!(
            reported
                .matches("error[2-0002]: `MissingProvider` is not found")
                .count(),
            1,
            "{label}: {reported}"
        );
    }

    let declarations = "trait Family {}\nstruct Subject {}\nstruct Provider<T> { value: T }";
    let written = load_standalone(
        &mut db,
        "written_provider_argument",
        &format!("{declarations}\nfn inspect(_ value: Provider<MissingProviderArgument>) {{}}\n"),
    );
    let ordinary = collect_file_diagnostics(&db, written);
    let diagnostic = "error[2-0002]: `MissingProviderArgument` is not found";
    assert_eq!(ordinary.matches(diagnostic).count(), 1, "{ordinary}");
    let source = format!(
        "{declarations}\nimpl Family for Subject with (Provider<MissingProviderArgument>)\n"
    );
    let file = load_standalone(&mut db, "provider_argument", &source);
    let error = prepare_file(&mut db, file).expect_err("provider argument must be checked");
    let reported = error.located(&db);
    assert_eq!(reported.matches(diagnostic).count(), 1, "{reported}");

    let declarations = "trait Family {}\nstruct Subject {}\nstruct Provider<const N: usize> {}";
    let written = load_standalone(
        &mut db,
        "written_provider_capacity",
        &format!("{declarations}\nfn inspect(_ value: Provider<true>) {{}}\n"),
    );
    let ordinary = collect_file_diagnostics(&db, written);
    let diagnostic = "error[3-0011]: given type doesn't match the expected const type";
    assert_eq!(ordinary.matches(diagnostic).count(), 1, "{ordinary}");
    let source = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, empty}

trait Family {}
struct Subject {}
struct Provider<const N: usize> {}
impl<const N: usize> Derive<trait Family> for Provider<N> {
    const fn derive(_ ty: Type) -> Code<Item> { empty<Item>() }
}
impl Family for Subject with (Provider<true>)
"#;
    let file = load_standalone(&mut db, "provider_capacity", source);
    let error = prepare_file(&mut db, file).expect_err("invalid provider const argument must fail");
    let reported = error.located(&db);
    assert_eq!(error.individual_errors().count(), 1, "{reported}");
    assert_eq!(reported.matches(diagnostic).count(), 1, "{reported}");
    let range = usize::from(error.range().start())..usize::from(error.range().end());
    assert!(
        matches!(source[range].trim_end(), "Provider<true>" | "true"),
        "{reported}"
    );
    let repaired = source.replace("Provider<true>", "Provider<1>");
    prepare_and_check_standalone(&mut db, "provider_capacity_repaired", &repaired);

    let both = source.replace("for Subject with", "for MissingSubject with");
    for (name, source, provider_error_count) in [
        ("invalid_provider_and_target", both.clone(), 1),
        (
            "invalid_target_only",
            both.replace("Provider<true>", "Provider<1>"),
            0,
        ),
    ] {
        let file = load_standalone(&mut db, name, &source);
        let error = prepare_file(&mut db, file).expect_err("the receiver type is undefined");
        let reported = error.located(&db);
        assert_eq!(
            reported.matches(diagnostic).count(),
            provider_error_count,
            "{reported}"
        );
        assert_eq!(
            reported
                .matches("error[2-0002]: `MissingSubject` is not found")
                .count(),
            1,
            "{reported}"
        );
    }

    let signature = r#"use core::derive::Derive
use core::meta::{Code, Expr, Item, Type, empty}

trait Family {}
struct Subject {}
struct Provider {}
impl Derive<trait Family> for Provider {
    const fn derive(_ subject: Type) -> Code<Expr> { quote { true } }
}
impl Family for Subject with (Provider)
fn unrelated() -> u256 { false }
"#;
    let file = load_standalone(&mut db, "invalid_provider_signature", signature);
    let error = prepare_file(&mut db, file).expect_err("the provider signature is invalid");
    let reported = error.located(&db);
    assert_eq!(reported.matches("error[6-0008]").count(), 1, "{reported}");
    assert_eq!(reported.matches("error[8-0000]").count(), 1, "{reported}");
    assert!(!reported.contains("SignatureMismatch"), "{reported}");
    let repaired = signature.replace(
        "Code<Expr> { quote { true } }",
        "Code<Item> { empty<Item>() }",
    );
    let file = load_standalone(&mut db, "repaired_provider_signature", &repaired);
    assert!(prepare_file(&mut db, file).unwrap());
    let reported = collect_file_diagnostics(&db, file);
    assert_eq!(reported.matches("error[6-0008]").count(), 0, "{reported}");
    assert_eq!(reported.matches("error[8-0000]").count(), 1, "{reported}");
}

#[test]
fn derives_check_inline_provider_constants_as_written_types() {
    let declarations = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, empty}
trait Family {}
struct Subject {}
struct Provider<const N: usize> {}
impl<const N: usize> Derive<trait Family> for Provider<N> {
    const fn derive(_ subject: Type) -> Code<Item> { empty<Item>() }
}
"#;
    let mut db = new_db();
    let control = load_standalone(
        &mut db,
        "ordinary_inline_const",
        &format!("{declarations}fn inspect(_ value: Provider<{{ missing() }}>) {{}}\n"),
    );
    let ordinary = collect_file_diagnostics(&db, control);
    let message = "error[8-0012]";
    assert_eq!(ordinary.matches(message).count(), 1, "{ordinary}");
    let derived =
        format!("{declarations}impl Family for Subject with (Provider<{{ missing() }}>)\n");
    for (label, source, receiver_error_count) in [
        ("derive_inline_const", derived.clone(), 0),
        (
            "derive_inline_const_and_missing_receiver",
            derived.replace("for Subject with", "for MissingSubject with"),
            1,
        ),
    ] {
        let file = load_standalone(&mut db, label, &source);
        let error = prepare_file(&mut db, file).expect_err("the inline constant failed");
        let reported = error.located(&db);
        assert_eq!(reported.matches(message).count(), 1, "{reported}");
        assert_eq!(
            reported
                .matches("error[2-0002]: `MissingSubject` is not found")
                .count(),
            receiver_error_count,
            "{reported}"
        );
        assert!(
            !reported.contains("invalid derive provider type"),
            "{reported}"
        );
        assert!(
            !reported.contains("derive target admission failed"),
            "{reported}"
        );
        assert!(db.generation_inputs().is_empty(&db));
    }

    let repaired = derived.replace("{ missing() }", "1");
    prepare_and_check_standalone(&mut db, "repaired_derive_inline_const", &repaired);
}

#[test]
fn failed_provider_alias_keeps_its_declaration_diagnostic() {
    let declarations = r#"trait Family {}
struct Subject {}
struct Provider {}
type Broken = MissingAliasBody
type Reexport = Broken
type Alias<T> = Reexport
"#;
    let diagnostic = "error[2-0002]: `MissingAliasBody` is not found";
    let mut db = new_db();
    for (name, argument, receiver, other) in [
        ("alias", "u8", "Subject", None),
        (
            "alias_and_receiver",
            "u8",
            "MissingReceiver",
            Some("MissingReceiver"),
        ),
        (
            "alias_and_written_argument",
            "MissingArgument",
            "Subject",
            Some("MissingArgument"),
        ),
    ] {
        let written = format!("{declarations}fn inspect(_ value: Alias<{argument}>) {{}}\n");
        let file = load_standalone(&mut db, &format!("written_{name}"), &written);
        let ordinary = collect_file_diagnostics(&db, file);
        assert_eq!(ordinary.matches(diagnostic).count(), 1, "{ordinary}");

        let derive = format!("{declarations}impl Family for {receiver} with (Alias<{argument}>)\n");
        let file = load_standalone(&mut db, name, &derive);
        let error = prepare_file(&mut db, file).expect_err("the alias declaration is invalid");
        let reported = error.located(&db);
        assert!(db.generation_inputs().is_empty(&db));
        assert_eq!(reported.matches(diagnostic).count(), 1, "{reported}");
        assert!(
            !reported.contains("invalid derive provider type")
                && !reported.contains("that applies"),
            "{reported}"
        );
        if let Some(other) = other {
            let other = format!("error[2-0002]: `{other}` is not found");
            assert_eq!(reported.matches(&other).count(), 1, "{reported}");
        }
    }

    let repaired_alias = declarations.replace("MissingAliasBody", "Provider");
    let file = load_standalone(
        &mut db,
        "alias_without_implementation",
        &format!("{repaired_alias}impl Family for Subject with (Alias<u8>)\n"),
    );
    let error = prepare_file(&mut db, file).expect_err("no provider implementation applies");
    let reported = error.located(&db);
    assert!(reported.contains("that applies"), "{reported}");
    assert!(!reported.contains(diagnostic), "{reported}");
    assert!(db.generation_inputs().is_empty(&db));
}

#[test]
fn cyclic_provider_alias_reports_the_ordinary_cycle() {
    let declarations = "trait Family {}\nstruct Subject {}\ntype Left = Right\ntype Right = Left\n";
    let mut db = new_db();
    let file = load_standalone(
        &mut db,
        "written_alias_cycle",
        &format!("{declarations}fn inspect(_ value: Left) {{}}\n"),
    );
    let ordinary = collect_file_diagnostics(&db, file);
    let diagnostic = ordinary
        .lines()
        .find(|line| line.starts_with("error[3-0004]"))
        .unwrap_or_else(|| panic!("missing ordinary alias cycle: {ordinary}"));
    let file = load_standalone(
        &mut db,
        "derive_alias_cycle",
        &format!("{declarations}impl Family for Subject with (Left)\n"),
    );
    let error = prepare_file(&mut db, file).expect_err("the provider alias is cyclic");
    let reported = error.located(&db);
    assert!(reported.contains(diagnostic), "{reported}");
    assert!(
        !reported.contains("invalid derive provider type"),
        "{reported}"
    );
    assert!(db.generation_inputs().is_empty(&db));
}

#[test]
fn failed_provider_defaults_keep_their_declaration_diagnostics() {
    let common = r#"use core::derive::Derive
trait Family {}
struct Box<T> {}
struct Subject {}
"#;
    for (name, provider, declaration) in [
        (
            "adt",
            "Provider",
            "struct Provider<T, U = Box<String<u8>>> {}\n",
        ),
        (
            "alias",
            "Alias",
            "struct Provider<T, U> {}\ntype Alias<T, U = Box<String<u8>>> = Provider<T, U>\n",
        ),
    ] {
        let mut db = new_db();
        let declarations = format!(
            "{common}{declaration}impl<T, U> Derive<trait Family> for Provider<T, U> {{}}\n"
        );
        for (argument, independent) in [("u8", false), ("MissingArgument", true)] {
            let provider = format!("{provider}<{argument}>");
            let written = format!("{declarations}fn inspect(_ value: {provider}) {{}}\n");
            let file = load_standalone(&mut db, &format!("written_{name}_{argument}"), &written);
            let ordinary = collect_file_diagnostics(&db, file);
            let derived = format!("{declarations}impl Family for Subject with ({provider})\n");
            let file = load_standalone(&mut db, &format!("derive_{name}_{argument}"), &derived);
            let error = prepare_file(&mut db, file).expect_err("the omitted default is invalid");
            let reported = error.located(&db);
            for report in [&ordinary, &reported] {
                assert_eq!(report.matches("error[3-0012]").count(), 1, "{report}");
                assert_eq!(
                    report
                        .matches("error[2-0002]: `MissingArgument` is not found")
                        .count(),
                    usize::from(independent),
                    "{report}"
                );
            }
            assert!(
                !reported.contains("invalid derive provider type"),
                "{reported}"
            );
            assert!(db.generation_inputs().is_empty(&db));
        }

        let overridden =
            format!("{declarations}impl Family for Subject with ({provider}<u8, u8>)\n");
        let file = load_standalone(&mut db, &format!("overridden_{name}"), &overridden);
        let result = prepare_file(&mut db, file);
        let diagnostics = if name == "adt" {
            let error = result.expect_err("the provider declaration itself is invalid");
            assert!(db.generation_inputs().is_empty(&db));
            error.located(&db)
        } else {
            assert!(result.unwrap_or_else(|error| panic!("{}", error.located(&db))));
            collect_file_diagnostics(&db, file)
        };
        assert_eq!(
            diagnostics.matches("error[3-0012]").count(),
            1,
            "{diagnostics}"
        );
        assert!(
            !diagnostics.contains("provider application not admitted"),
            "{diagnostics}"
        );
    }
}

#[test]
fn generic_provider_selection_and_evaluation_use_the_written_header() {
    let source = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, type_of}

trait Family {
    type Output
    const fn value(own self) -> Self::Output
}
struct Subject<T> { value: T }
struct Other<T> { value: T }
struct Via<T> {}
type Alias<T> = Via<T>
impl<T> Derive<trait Family> for Via<T> {
    const fn interface(_ subject: Type) -> Code<Item> {
        let output = type_of<T>()
        quote { type Output = ${output} }
    }
    const fn derive(_ subject: Type) -> Code<Item> {
        quote { const fn value(own self) -> Self::Output { self.value } }
    }
}
impl<T> Family for Subject<T> with (Via<T>)
impl<T> Family for Other<T> with (Alias<T>)

const fn infer<T>(_ subject: own Subject<T>) -> T { subject.value() }

const fn both() -> bool {
    let word: u256 = 7
    let generic = infer(Subject { value: true })
    let alias = Other { value: word }.value()
    generic && alias == 7
}
"#;
    let headers =
        "impl<T> Family for Subject<T> with (Via<T>)\nimpl<T> Family for Other<T> with (Alias<T>)";
    let reversed =
        "impl<T> Family for Other<T> with (Alias<T>)\nimpl<T> Family for Subject<T> with (Via<T>)";
    let mut db = new_db();
    for (name, source) in [
        ("generic_provider", source.to_owned()),
        (
            "generic_provider_reversed",
            source.replace(headers, reversed),
        ),
    ] {
        let file = prepare_and_check_standalone(&mut db, name, &source);
        assert_eq!(eval_const(&db, file, "both"), "true");
    }

    let unavailable = source.replace(
        "impl<T> Derive<trait Family> for Via<T>",
        "trait Mark {}\nimpl Mark for bool {}\nimpl Mark for u256 {}\nimpl<T: Mark> Derive<trait Family> for Via<T>",
    );
    let repaired = unavailable
        .replace(
            "impl<T> Family for Subject",
            "impl<T: Mark> Family for Subject",
        )
        .replace("impl<T> Family for Other", "impl<T: Mark> Family for Other")
        .replace("const fn infer<T>", "const fn infer<T: Mark>");
    let file = load_standalone(&mut db, "generic_provider_unavailable", &unavailable);
    let url = file.url(&db).unwrap();
    let error = prepare_file(&mut db, file).expect_err("the provider requires a missing bound");
    let reported = error.located(&db);
    assert_eq!(reported.matches("that applies").count(), 2, "{reported}");
    db.workspace().update(&mut db, url, repaired);
    prepare_file(&mut db, file).unwrap_or_else(|error| panic!("{}", error.located(&db)));
    assert_eq!(eval_const(&db, file, "both"), "true");

    let mut alias_db = new_db();
    let constrained_alias = source.replace(
        "type Alias<T> = Via<T>",
        "trait Mark {}\nimpl Mark for u256 {}\ntype Alias<T: Mark> = Via<T>",
    );
    let ordinary_alias_use = constrained_alias
        .replace(headers, "fn inspect<T>(_ provider: Alias<T>) {}")
        .split("const fn infer")
        .next()
        .unwrap()
        .to_owned();
    let file = load_standalone(
        &mut alias_db,
        "ordinary_provider_alias_bound",
        &ordinary_alias_use,
    );
    let ordinary = collect_file_diagnostics(&alias_db, file);
    let diagnostic = ordinary
        .lines()
        .find(|line| line.starts_with("error["))
        .unwrap_or_else(|| panic!("the ordinary alias application lacks a bound: {ordinary}"));

    let file = load_standalone(
        &mut alias_db,
        "derive_provider_alias_bound",
        &constrained_alias,
    );
    let error = prepare_file(&mut alias_db, file).expect_err("the provider alias requires a bound");
    let reported = error.located(&alias_db);
    assert_eq!(reported.matches(diagnostic).count(), 1, "{reported}");
    assert!(alias_db.generation_inputs().is_empty(&alias_db));
    let repaired =
        constrained_alias.replace("impl<T> Family for Other", "impl<T: Mark> Family for Other");
    let file =
        prepare_and_check_standalone(&mut alias_db, "repaired_provider_alias_bound", &repaired);
    assert_eq!(eval_const(&alias_db, file, "both"), "true");

    let abstract_provider = r#"use core::derive::Derive
trait Family {}
struct Subject<P> {}
impl<P: Derive<trait Family>> Family for Subject<P> with (P)
"#;
    let file = load_standalone(&mut db, "abstract_provider", abstract_provider);
    let error = prepare_file(&mut db, file).expect_err("a bound does not supply provider code");
    let reported = error.located(&db);
    assert_eq!(
        reported
            .matches("A header bound alone does not supply provider code")
            .count(),
        1,
        "{reported}"
    );
    let range = usize::from(error.range().start())..usize::from(error.range().end());
    assert_eq!(&abstract_provider[range], "P");

    let dependent_value = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

trait Family { const fn value() -> usize }
struct Subject<const N: usize> {}
struct Via<const N: usize> {}
impl<const N: usize> Derive<trait Family> for Via<N> {
    const fn derive(_ subject: Type) -> Code<Item> {
        if N == 0 {
            quote { const fn value() -> usize { 0 } }
        } else {
            quote { const fn value() -> usize { 1 } }
        }
    }
}
impl<const N: usize> Family for Subject<N> with (Via<N>)
const fn answer() -> usize { <Subject<3> as Family>::value() }
"#;
    let file = load_standalone(&mut db, "provider_needs_a_value", dependent_value);
    let error = prepare_file(&mut db, file).expect_err("the value is unknown during generation");
    let reported = error.located(&db);
    assert_eq!(
        reported
            .matches("it depends on a value that is not known where the header is written")
            .count(),
        1,
        "{reported}"
    );
    let repaired = dependent_value.replace("with (Via<N>)", "with (Via<4>)");
    let file = prepare_and_check_standalone(&mut db, "provider_value_is_known", &repaired);
    assert_eq!(eval_const(&db, file, "answer"), "1");

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_package(
        &root.join("api"),
        "api",
        &[],
        &[("src/lib.fe", "pub trait Label { const fn label() -> u256 }")],
    );
    let provider = r#"use api::Label
use core::derive::Derive
use core::meta::{Code, Item, Type}

pub struct Via<T> {}
impl<T> Derive<trait Label> for Via<T> {
    const fn derive(_ subject: Type) -> Code<Item> {
        quote { const fn label() -> u256 { NUMBER } }
    }
}
"#;
    for (name, number) in [("first", "1"), ("later", "2")] {
        write_package(
            &root.join(name),
            name,
            &[("api", "../api")],
            &[("src/lib.fe", &provider.replace("NUMBER", number))],
        );
    }
    let client = r#"use api::Label

struct Subject<T> {}
type Choice<T> = first::Via<T>
impl<T> Label for Subject<T> with (Choice<T>)

const fn answer() -> u256 { <Subject<bool> as Label>::label() }
"#;
    let client_url = write_package(
        &root.join("client"),
        "client",
        &[
            ("api", "../api"),
            ("first", "../first"),
            ("later", "../later"),
        ],
        &[("src/lib.fe", client)],
    );
    let mut db = new_db();
    assert!(!init_ingot(&mut db, &client_url));
    let lib = client_url.join("src/lib.fe").unwrap();
    let file = db.workspace().get(&db, &lib).unwrap();
    for (text, expected) in [
        (client.to_owned(), "1"),
        (client.replace("first::Via", "later::Via"), "2"),
    ] {
        db.workspace().update(&mut db, lib.clone(), text);
        prepare_ingots(&mut db, std::slice::from_ref(&client_url))
            .unwrap_or_else(|error| panic!("{}", error.located(&db)));
        assert_eq!(eval_const(&db, file, "answer"), expected);
    }
}

#[test]
fn failed_derives_report_independent_bodies_and_clear_unavailable_plans() {
    let source = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, empty}

trait Measure { type Out }
struct Subject {}
struct Provider {}
impl Derive<trait Measure> for Provider {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote { type Out = u256 }
    }
    const fn derive(_ ty: Type) -> Code<Item> {
        empty<Item>()
    }
}
impl Measure for Subject with (Provider)
fn unrelated() -> u256 { 1 }
fn uses_equation(_ value: <Subject as Measure>::Out) -> u256 { value }
"#;
    let mut db = new_db();
    let file = load_standalone(&mut db, "derive_failure_recovery", source);
    let url = file.url(&db).unwrap();
    assert!(prepare_file(&mut db, file).unwrap());
    assert!(collect_file_diagnostics(&db, file).is_empty());

    let with_authored_error =
        source.replace("unrelated() -> u256 { 1 }", "unrelated() -> u256 { false }");
    for (needle, replacement, generation_error) in [
        (
            "with (Provider)",
            "with (MissingProvider)",
            "error[2-0002]: `MissingProvider` is not found",
        ),
        (
            "type Out = u256",
            "fn unexpected() {}",
            "error[19-0000]: a derive interface quotation may only produce associated types or shapes",
        ),
        (
            "empty<Item>()",
            "quote { impl Measure for u256 { type Out = u256 } }",
            "error[19-0000]: `impl` declarations are not allowed inside generated code",
        ),
    ] {
        let broken = with_authored_error.replace(needle, replacement);
        let file = db.workspace().update(&mut db, url.clone(), broken);
        let failure = prepare_file(&mut db, file).expect_err("generation must fail");
        let diagnostics = failure.located(&db);
        assert_eq!(
            diagnostics
                .lines()
                .filter(|line| *line == generation_error)
                .count(),
            1,
            "{diagnostics}"
        );
        assert_eq!(
            diagnostics.matches("error[8-0000]").count(),
            1,
            "{diagnostics}"
        );
        assert!(diagnostics.contains("false"), "{diagnostics}");
        assert!(
            !diagnostics.contains("derive request was not prepared")
                && !diagnostics.contains("unfinished derive interface")
                && !diagnostics.contains("doesn't implement `Measure`"),
            "{diagnostics}"
        );
        assert!(db.generation_inputs().is_empty(&db));

        let file = db.workspace().update(&mut db, url.clone(), source.into());
        assert!(prepare_file(&mut db, file).unwrap());
        assert!(collect_file_diagnostics(&db, file).is_empty());
    }
}

#[test]
fn failed_packages_report_each_authored_check_in_both_orders() {
    let tmp = tempfile::tempdir().unwrap();
    let make = |name: &str, body: &str, other_file: &str| {
        write_package(
            &tmp.path().join(name),
            name,
            &[],
            &[("src/lib.fe", body), ("src/more.fe", other_file)],
        )
    };
    let lookup = make(
        "lookup",
        "pub trait Mark {}\npub struct First {}\nimpl Mark for First with (MissingFirst)",
        "use super::Mark\npub struct Second {}\nimpl Mark for Second with (MissingSecond)",
    );
    let body = make(
        "body",
        r#"use core::derive::Derive
use core::meta::{Code, Item, Type, empty}
pub trait Mark {}
pub struct First {}
pub struct Broken {}
impl Derive<trait Mark> for Broken {
    const fn derive(_ ty: Type) -> Code<Item> {
        let _number: u256 = false
        let _flag: bool = 1
        empty<Item>()
    }
}
impl Mark for First with (Broken)
"#,
        "use super::{Broken, Mark}\npub struct Second {}\nimpl Mark for Second with (Broken)\nfn unrelated() -> bool { 2 }",
    );
    let mut db = new_db();
    assert!(!init_ingot(&mut db, &lookup));
    assert!(!init_ingot(&mut db, &body));
    for roots in [
        [lookup.clone(), body.clone()],
        [body.clone(), lookup.clone()],
    ] {
        let results = fe_driver::generation::prepare_ingots_by_package(&mut db, &roots);
        assert_eq!(results.len(), 2);
        let errors = |wanted| {
            results
                .iter()
                .find(|(url, _)| url == wanted)
                .unwrap()
                .1
                .as_ref()
                .expect_err("preparation failed")
                .located(&db)
        };
        let lookup_errors = errors(&lookup);
        assert_eq!(
            lookup_errors.matches("error[2-0002]").count(),
            2,
            "{lookup_errors}"
        );
        for (name, location) in [
            ("MissingFirst", "src/lib.fe:3:27"),
            ("MissingSecond", "src/more.fe:3:28"),
        ] {
            let message = format!("error[2-0002]: `{name}` is not found");
            assert!(
                lookup_errors.lines().any(|line| line == message),
                "{lookup_errors}"
            );
            assert!(lookup_errors.contains(location), "{lookup_errors}");
        }
        let body_errors = errors(&body);
        assert_eq!(
            body_errors.matches("error[8-0000]").count(),
            3,
            "{body_errors}"
        );
        assert!(db.generation_inputs().is_empty(&db));
    }
}

#[test]
fn ingot_keyed_normalization_preserves_pending_across_stages_and_alias_packages() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let dep_url = write_package(
        &root.join("dep_iface"),
        "dep_iface",
        &[],
        &[(
            "src/lib.fe",
            r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait Tag {
    type Out
    const fn value() -> u256
}

pub struct TagProv {}
impl Derive<trait Tag> for TagProv {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote { type Out = u256 }
    }
    const fn derive(_ ty: Type) -> Code<Item> {
        quote { const fn value() -> u256 { 21 } }
    }
}

pub struct Seed {}
impl Tag for Seed with (TagProv)
"#,
        )],
    );

    let alias_url = write_package(
        &root.join("alias_pkg"),
        "alias_pkg",
        &[("dep_iface", "../dep_iface")],
        &[(
            "src/lib.fe",
            r#"pub use dep_iface::{Seed, Tag, TagProv}
pub type SeedAlias = Seed
"#,
        )],
    );

    let app_url = write_package(
        &root.join("app_stage"),
        "app_stage",
        &[("alias_pkg", "../alias_pkg")],
        &[(
            "src/lib.fe",
            r#"use alias_pkg::{SeedAlias, Tag, TagProv}

pub struct Local {}
impl Tag for Local with (TagProv)

pub type DepOut = <SeedAlias as Tag>::Out
pub type LocalOut = <Local as Tag>::Out

pub const fn check_both() -> u256 {
    let a: DepOut = <SeedAlias as Tag>::value()
    let b: LocalOut = <Local as Tag>::value()
    a + b
}
"#,
        )],
    );

    let mut db = new_db();
    assert!(!init_ingot(&mut db, &app_url));
    prepare_ingots(&mut db, std::slice::from_ref(&app_url)).unwrap_or_else(|err| {
        panic!(
            "multi-package stage preparation failed: {}",
            err.located(&db)
        )
    });

    for url in [&dep_url, &alias_url, &app_url] {
        let diags = collect_ingot_diagnostics(&db, url);
        assert!(
            diags.is_empty(),
            "unexpected diagnostics in {url}:\n{diags}"
        );
    }

    // Verify in the SAME database that Stage::InterfaceInput of `app_stage` still
    // treats `<Local as Tag>::Out` as PendingProvider while `Stage::Prepared` resolves it.
    let app_lib = db
        .workspace()
        .get(&db, &app_url.join("src/lib.fe").unwrap())
        .unwrap();
    assert_eq!(eval_const(&db, app_lib, "check_both"), "42");

    fn find_alias_ty<'db>(
        db: &'db DriverDataBase,
        module: hir::hir_def::TopLevelMod<'db>,
        name: &str,
    ) -> hir::analysis::ty::ty_def::TyId<'db> {
        let alias = module
            .all_type_aliases(db)
            .iter()
            .copied()
            .find(|alias| {
                alias
                    .name(db)
                    .to_opt()
                    .is_some_and(|id| id.data(db) == name)
            })
            .unwrap_or_else(|| panic!("missing alias `{name}`"));
        alias.ty(db)
    }

    let stage_in_mod = db.top_mod_in(app_lib, common::ingot::Stage::InterfaceInput);
    let empty_assumptions = hir::analysis::ty::trait_resolution::PredicateListId::empty_list(&db);
    let stage_in_local = hir::analysis::ty::normalize::normalize_ty(
        &db,
        find_alias_ty(&db, stage_in_mod, "LocalOut"),
        stage_in_mod.scope(),
        empty_assumptions,
    );
    assert!(
        matches!(
            stage_in_local.data(&db),
            hir::analysis::ty::ty_def::TyData::AssocTy(_)
        ),
        "Stage::InterfaceInput must keep local derive projection pending/symbolic even after Stage::Prepared resolved it in the same DB, got {}",
        stage_in_local.pretty_print(&db)
    );
    let stage_in_dep = hir::analysis::ty::normalize::normalize_ty(
        &db,
        find_alias_ty(&db, stage_in_mod, "DepOut"),
        stage_in_mod.scope(),
        empty_assumptions,
    );
    assert_eq!(
        stage_in_dep.pretty_print(&db),
        "u256",
        "Stage::InterfaceInput must still normalize sealed dependency projection through alias_pkg"
    );
    let prepared_mod = db.top_mod(app_lib);
    let prepared_local = hir::analysis::ty::normalize::normalize_ty(
        &db,
        find_alias_ty(&db, prepared_mod, "LocalOut"),
        prepared_mod.scope(),
        empty_assumptions,
    );
    assert_eq!(
        prepared_local.pretty_print(&db),
        "u256",
        "Stage::Prepared must resolve local derive projection in the same DB"
    );
}

#[test]
fn provider_phase_advice_requires_a_pending_read() {
    let source = r#"
use core::derive::Derive
use core::meta::{Code, Item, Type}

trait Label { fn read() -> u256 }
struct Subject {}
struct Provider {}
impl Derive<trait Label> for Provider {
    const fn derive(_ ty: Type) -> Code<Item> {
        let missing = value()
        quote { fn read() -> u256 { ${missing} } }
    }
}
impl Label for Subject with (Provider)
"#;
    let unrelated = r#"
const fn unrelated() -> Code<Item> {
    quote { fn value() -> u256 { 42 } }
}
"#;
    let mut db = new_db();
    let with_quote = format!("{source}\n{unrelated}");
    for text in [source, with_quote.as_str()] {
        let file = load_standalone(&mut db, "missing_provider_helper", text);
        let error = prepare_file(&mut db, file).expect_err("the helper is missing");
        let report = error.located(&db);
        assert_eq!(report.matches("error[8-0012]").count(), 1, "{report}");
        assert!(report.contains("value"), "{report}");
        assert!(
            !report.contains("ungenerated") && !report.contains("generated body"),
            "{report}"
        );
        assert!(db.generation_inputs().is_empty(&db));
    }
    let repaired = format!("{with_quote}\nconst fn value() -> u256 {{ 29 }}\n");
    prepare_and_check_standalone(&mut db, "missing_provider_helper", &repaired);

    let pending = r#"
use core::derive::Derive
use core::meta::{Code, Item, Type}
trait Shape { type Repr }
trait Width { fn width() -> usize }
struct Leaf {}
struct Consumer {}
struct ShapeProvider {}
struct WidthProvider {}
impl Derive<trait Shape> for ShapeProvider {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote { type Repr = bool }
    }
}
const fn constrained<T: Shape<Repr = bool>>() -> usize { 1 }
const fn read_equation() -> usize { constrained<Leaf>() }
impl Derive<trait Width> for WidthProvider {
    const fn derive(_ ty: Type) -> Code<Item> {
        let count = read_equation()
        quote { fn width() -> usize { ${count} } }
    }
}
impl Width for Consumer with (WidthProvider)
impl Shape for Leaf with (ShapeProvider)
"#;
    let file = load_standalone(&mut db, "pending_provider_helper", pending);
    let error = prepare_file(&mut db, file).expect_err("the equation is pending");
    let report = error.located(&db);
    assert_eq!(report.matches("error[6-0007]").count(), 1, "{report}");
    assert!(report.contains("Leaf: Shape<Repr = bool>"), "{report}");
    assert!(
        report.contains("defer this read to the generated body"),
        "{report}"
    );
    assert!(!error.related().is_empty(), "{report}");
}

#[test]
fn provider_assertion_reports_the_operation_and_an_edit() {
    let source = r#"
use core::derive::Derive
use core::meta::{Code, Item, Type}
trait Label { fn value() -> u256 }
struct Subject {}
struct Provider {}
impl Derive<trait Label> for Provider {
    const fn derive(_ ty: Type) -> Code<Item> {
        assert!(false, "unsupported subject")
        quote { fn value() -> u256 { 29 } }
    }
}
impl Label for Subject with (Provider)
"#;
    let mut db = new_db();
    let file = load_standalone(&mut db, "provider_assertion", source);
    let error = prepare_file(&mut db, file).expect_err("false assertion must stop generation");
    let report = error.located(&db);
    assert!(
        report.contains("assertion failed during provider evaluation"),
        "{report}"
    );
    assert!(report.contains("unsupported subject"), "{report}");
    assert!(
        report.contains("Make this condition true for the requesting type."),
        "{report}"
    );
    let range = error.range();
    let written = &source[usize::from(range.start())..usize::from(range.end())];
    assert!(
        written.contains("assert!") || written.contains("false"),
        "{report}"
    );
    assert!(error.related_request().is_some(), "{report}");
    assert!(db.generation_inputs().is_empty(&db));

    let repaired = source.replace("assert!(false", "assert!(true");
    prepare_and_check_standalone(&mut db, "provider_assertion", &repaired);
}

#[test]
fn reflected_fields_keep_their_applied_owner() {
    let source = r#"
use core::derive::Derive
use core::meta::{Code, Item, Type, field, field_binding, type_of, type_pat, variant, variant_field, variant_pat}

trait Read {
    const fn project(self, _ other: Self) -> u256
    const fn read_other(self, _ other: Other) -> bool
    const fn make() -> Self
    const fn binding(self) -> u256
    const fn destructure(self) -> u256
    const fn products(self) -> u256
    const fn read_cell(self, _ cell: Cell<bool>) -> bool
}
struct Subject { first: u256, value: u256 }
struct Other { value: bool }
struct Cell<T> { value: T }
type Alias<T> = Cell<T>
enum Sum { Left { value: u256 }, Right { value: u256 } }
struct Provider {}
impl Derive<trait Read> for Provider {
    const fn derive(_ ty: Type) -> Code<Item> {
        let other_type = type_of<Other>()
        let projection = field(ty, 1)
        let other_field = field(other_type, 0)
        let initializer = field(ty, 1)
        let pattern = type_pat(ty, 0)
        let binding = field_binding(field(ty, 1), 0)
        let shadow_pattern = type_pat(ty, 0)
        let shadow_binding = field_binding(field(ty, 1), 0)
        let label = field(ty, 1)
        let generic_field = field(type_of<Alias<u256>>(), 0)
        let boolean_field = field(type_of<Alias<bool>>(), 0)
        let tuple_type = type_of<(bool, u256)>()
        let tuple_field = field(tuple_type, 1)
        let tuple_pattern = type_pat(tuple_type, 1)
        let tuple_binding = field_binding(field(tuple_type, 1), 1)
        let right = variant(type_of<Sum>(), 1)
        let variant_label = variant_field(right, 0)
        let variant_pattern = variant_pat(right, 2)
        let variant_binding = field_binding(variant_field(right, 0), 2)
        quote {
            const fn project(self, _ other: Self) -> u256 { other.${projection} }
            const fn read_other(self, _ other: Other) -> bool {
                let adjusted = ref other
                adjusted.${other_field}
            }
            const fn make() -> Self { Subject { first: 11, ${initializer}: 29 } }
            const fn binding(self) -> u256 {
                let ${pattern} = self
                let outer = ${binding}
                let nested = Subject { first: 37, value: 31 }
                let inner = {
                    let ${shadow_pattern} = nested
                    ${shadow_binding}
                }
                outer + inner
            }
            const fn destructure(self) -> u256 {
                let Subject { first: _, ${label}: selected } = self
                selected
            }
            const fn products(self) -> u256 {
                let cell = Cell { ${generic_field}: self.value }
                let tuple = (true, 2 as u256)
                let ${tuple_pattern} = tuple
                let tagged = Sum::Right { ${variant_label}: 3 }
                let payload = match tagged { ${variant_pattern} => ${variant_binding}, _ => 0 }
                cell.${generic_field} + tuple.${tuple_field} + ${tuple_binding} + payload
            }
            const fn read_cell(self, _ cell: Cell<bool>) -> bool { cell.${boolean_field} }
        }
    }
}
impl Read for Subject with (Provider)

const fn unrelated() -> u256 { 1 }

const fn answer() -> bool {
    let made = <Subject as Read>::make()
    let other = Subject { first: 99, value: 17 }
    made.project(other) == 17
        && made.read_other(Other { value: true })
        && made.binding() == 60
        && made.destructure() == 29
        && made.products() == 36
        && made.read_cell(Cell { value: true })
}
"#;

    let mut db = new_db();
    let file = prepare_and_check_standalone(&mut db, "reflected_fields", source);
    let url = file.url(&db).unwrap();
    assert_eq!(eval_const(&db, file, "answer"), "true");

    let faults = [
        (
            "let boolean_field = field(type_of<Alias<bool>>(), 0)",
            "let boolean_field = field(type_of<Cell<!>>(), 0)",
            "${boolean_field}",
        ),
        (
            "let projection = field(ty, 1)",
            "let projection = field(other_type, 0)",
            "${projection}",
        ),
        (
            "let initializer = field(ty, 1)",
            "let initializer = field(other_type, 0)",
            "${initializer}",
        ),
        (
            "let binding = field_binding(field(ty, 1), 0)",
            "let binding = field_binding(field(other_type, 0), 0)",
            "${binding}",
        ),
        (
            "let label = field(ty, 1)",
            "let label = field(other_type, 0)",
            "${label}",
        ),
        (
            "let variant_label = variant_field(right, 0)",
            "let variant_label = variant_field(variant(type_of<Sum>(), 0), 0)",
            "${variant_label}",
        ),
        (
            "let variant_binding = field_binding(variant_field(right, 0), 2)",
            "let variant_binding = field_binding(variant_field(variant(type_of<Sum>(), 0), 0), 2)",
            "${variant_binding}",
        ),
        (
            "let tuple_field = field(tuple_type, 1)",
            "let tuple_field = field(type_of<(u256, u256)>(), 1)",
            "${tuple_field}",
        ),
        (
            "let cell = Cell { ${generic_field}: self.value }",
            "let cell: Cell<bool> = Cell { ${generic_field}: true }",
            "${generic_field}",
        ),
    ];

    for (original, wrong, splice) in faults {
        for independent_error in [false, true] {
            let mut edited = source.replace(original, wrong);
            if independent_error {
                edited = edited.replace(
                    "const fn unrelated() -> u256 { 1 }",
                    "const fn unrelated() -> u256 { false }",
                );
            }
            let at = edited.find(splice).unwrap();
            let line = edited[..at].lines().count();
            let column = at - edited[..at].rfind('\n').unwrap();
            let file = db.workspace().update(&mut db, url.clone(), edited);
            assert!(prepare_file(&mut db, file).unwrap());
            let diagnostics = collect_file_diagnostics(&db, file);
            assert_eq!(
                diagnostics.matches("error[").count(),
                1 + usize::from(independent_error),
                "{wrong}\n{diagnostics}"
            );
            assert_eq!(
                diagnostics.matches("error[8-0166]").count(),
                1,
                "{wrong}\n{diagnostics}"
            );
            assert!(
                diagnostics.contains(&format!("reflected_fields.fe:{line}:{column}")),
                "{wrong}\n{diagnostics}"
            );
            assert_eq!(
                diagnostics.matches("error[8-0000]").count(),
                usize::from(independent_error),
                "{wrong}\n{diagnostics}"
            );
        }
    }

    let shadowed = source
        .replace(
            "let shadow_pattern = type_pat(ty, 0)",
            "let shadow_pattern = type_pat(other_type, 0)",
        )
        .replace(
            "let nested = Subject { first: 37, value: 31 }",
            "let nested = Other { value: true }",
        );
    let file = db.workspace().update(&mut db, url.clone(), shadowed);
    assert!(prepare_file(&mut db, file).unwrap());
    let diagnostics = collect_file_diagnostics(&db, file);
    assert_eq!(diagnostics.matches("error[").count(), 1, "{diagnostics}");
    assert!(
        diagnostics.contains("the selected destructuring slot does not bind this component"),
        "{diagnostics}"
    );

    let inferred = source
        .replace(
            "Cell { ${generic_field}: self.value }",
            "Cell { ${generic_field}: false }",
        )
        .replace("cell.${generic_field} +", "self.value +");
    let file = db.workspace().update(&mut db, url.clone(), inferred);
    assert!(prepare_file(&mut db, file).unwrap());
    let diagnostics = collect_file_diagnostics(&db, file);
    assert_eq!(diagnostics.matches("error[").count(), 1, "{diagnostics}");
    assert_eq!(
        diagnostics.matches("error[8-0166]").count(),
        1,
        "{diagnostics}"
    );

    let edited = source.replace(
        "const fn unrelated() -> u256 { 1 }",
        "const fn unrelated() -> u256 { false }",
    );
    let file = db.workspace().update(&mut db, url.clone(), edited);
    assert!(prepare_file(&mut db, file).unwrap());
    let diagnostics = collect_file_diagnostics(&db, file);
    assert_eq!(diagnostics.matches("error[").count(), 1, "{diagnostics}");
    assert_eq!(
        diagnostics.matches("error[8-0000]").count(),
        1,
        "{diagnostics}"
    );

    let file = db.workspace().update(&mut db, url, source.into());
    assert!(prepare_file(&mut db, file).unwrap());
    assert!(collect_file_diagnostics(&db, file).is_empty());
    assert_eq!(eval_const(&db, file, "answer"), "true");

    let rigid = r#"
use core::derive::Derive
use core::meta::{Code, Item, Type, field, field_type}

trait Read { const fn observe(self) -> u256 }
struct Cell<T> { value: u256, marker: T }
struct Pair<T, U> { left: Cell<T>, right: Cell<U> }
struct Provider {}
impl Derive<trait Read> for Provider {
    const fn derive(_ ty: Type) -> Code<Item> {
        let selected = field(field_type(field(ty, 0)), 0)
        quote { const fn observe(self) -> u256 { self.left.${selected} } }
    }
}
impl<T, U> Read for Pair<T, U> with (Provider)

const fn answer() -> u256 {
    let left = Cell { value: 13, marker: true }
    let right = Cell { value: 27, marker: 2 as u256 }
    Pair { left, right }.observe()
}
"#;
    let mut db = new_db();
    let file = prepare_and_check_standalone(&mut db, "rigid_field_owners", rigid);
    assert_eq!(eval_const(&db, file, "answer"), "13");
    let url = file.url(&db).unwrap();
    let edited = rigid.replace("self.left.${selected}", "self.right.${selected}");
    let file = db.workspace().update(&mut db, url, edited);
    assert!(prepare_file(&mut db, file).unwrap());
    let diagnostics = collect_file_diagnostics(&db, file);
    assert_eq!(diagnostics.matches("error[").count(), 1, "{diagnostics}");
    assert_eq!(
        diagnostics.matches("error[8-0166]").count(),
        1,
        "{diagnostics}"
    );
}

#[test]
fn failed_interfaces_report_independent_contents_before_recovery() {
    let template = r#"
use core::derive::Derive
use core::meta::{Code, Item, Type, empty}

trait Allowed {}
impl Allowed for u256 {}
struct Bounded<T: Allowed> {}
struct Fixed<const N: usize> {}
trait Label {
    type Value = bool
    type Other
}
struct Subject {}
struct Writer {}
impl Derive<trait Label> for Writer {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote {
            MEMBERS
        }
    }

    const fn derive(_ ty: Type) -> Code<Item> {
        assert(false)
        empty<Item>()
    }
}
impl Label for Subject with (Writer)
"#;
    let known = "type Value = u256";
    let duplicate = "type Value = bool";
    let bad_value = "type Value = String<u8>";
    let bad_other = "type Other = MissingQuotedType";
    let bounded_other = "type Other = Bounded<bool>";
    let good_other = "type Other = u256";
    let mut db = new_db();
    let check =
        |db: &mut DriverDataBase, members: &[&str], codes: &[(&str, usize)], other_request| {
            let mut source = template.replace("MEMBERS", &members.join("\n            "));
            if other_request {
                source.push_str("\nstruct Second {}\nimpl Label for Second with (Writer)\n");
            }
            let file = load_standalone(db, "rejected_interface_contents", &source);
            let failure =
                prepare_file(db, file).expect_err("the candidate must remain unpublished");
            let report = failure.located(db);
            let count: usize = codes.iter().map(|(_, count)| count).sum();
            assert_eq!(report.matches("error[").count(), count, "{report}");
            for &(code, expected) in codes {
                assert_eq!(
                    report.matches(&format!("error[{code}]")).count(),
                    expected,
                    "{report}"
                );
            }
            assert!(!report.contains("assertion failed"), "{report}");
            assert!(db.generation_inputs().is_empty(db), "{report}");
            report
        };

    for (first, second) in [(known, duplicate), (duplicate, known)] {
        let report = check(
            &mut db,
            &[first, second, bad_other],
            &[("5-0007", 2), ("2-0002", 2)],
            true,
        );
        assert_eq!(
            report.matches("for the derive requested at").count(),
            4,
            "{report}"
        );
        check(
            &mut db,
            &[first, second, bounded_other],
            &[("5-0007", 1), ("6-0003", 1)],
            false,
        );
        check(
            &mut db,
            &[first, second, "type Other = Fixed<true>"],
            &[("5-0007", 1), ("3-0011", 1)],
            false,
        );
        check(
            &mut db,
            &[first, second],
            &[("5-0007", 1), ("6-0012", 1)],
            false,
        );
        for read in [
            "type Other = Bounded<Self::Value>",
            "type Other = Bounded<Subject::Value>",
            "type Other = Bounded<<Subject as Label>::Value>",
        ] {
            check(&mut db, &[first, second, read], &[("5-0007", 1)], false);
        }
    }
    for (first, second) in [(known, bad_value), (bad_value, known)] {
        check(
            &mut db,
            &[first, second, good_other],
            &[("5-0007", 1), ("3-0012", 1)],
            false,
        );
    }
    check(&mut db, &[known, bad_other], &[("2-0002", 1)], false);
    check(&mut db, &[known, bounded_other], &[("6-0003", 1)], false);
    check(
        &mut db,
        &[known, duplicate, good_other],
        &[("5-0007", 1)],
        false,
    );

    let fixed = template
        .replace(
            "MEMBERS",
            "type Value = u256\n            type Other = Bounded<Self::Value>",
        )
        .replace("        assert(false)\n", "");
    prepare_and_check_standalone(&mut db, "rejected_interface_contents", &fixed);
    let defaulted = fixed.replace(
        "type Value = u256\n            type Other = Bounded<Self::Value>",
        "type Other = u256",
    );
    prepare_and_check_standalone(&mut db, "rejected_interface_contents", &defaulted);

    let callable = r#"
use core::derive::Derive
use core::functional::Fn
use core::meta::{Code, Item, Type}
struct Subject {}
struct Writer {}
impl Derive<trait Fn(own u256) -> u256> for Writer {
    const fn interface(_ ty: Type) -> Code<Item> {
        quote { type Out = MissingQuotedType }
    }
}
impl Fn(own u256) -> u256 for Subject with (Writer)
"#;
    let file = load_standalone(&mut db, "rejected_callable_output", callable);
    let report = prepare_file(&mut db, file)
        .expect_err("unclean output")
        .located(&db);
    for code in ["5-0007", "2-0002"] {
        assert_eq!(
            report.matches(&format!("error[{code}]")).count(),
            1,
            "{report}"
        );
    }

    let authored = r#"
trait Label {
    type Value = bool
    type Other
}
struct Subject {}
impl Label for Subject {
    type Value = String<u8>
    type Value = u256
    type Other = MissingQuotedType
}
"#;
    let file = load_standalone(&mut db, "ordinary_interface_contents", authored);
    let report = collect_file_diagnostics(&db, file);
    for code in ["5-0007", "3-0012", "2-0002"] {
        assert_eq!(
            report.matches(&format!("error[{code}]")).count(),
            1,
            "{report}"
        );
    }

    let symbolic = r#"
use core::derive::Derive
use core::meta::{Code, Item, Type, type_of}

trait Allowed {}
impl Allowed for u256 {}
struct Bounded<T: Allowed> { value: T }
trait Label<T> {
    type Output
    const fn consume(_ value: Self::Output) -> u256
}
struct Subject<T> {}
struct Writer<T> {}

impl<T: Allowed> Derive<trait Label<T>> for Writer<T> {
    const fn interface(_ subject: Type) -> Code<Item> {
        let ty = type_of<T>()
        quote { type Output = Bounded<${ty}> }
    }
    const fn derive(_ subject: Type) -> Code<Item> {
        quote { const fn consume(_ value: Self::Output) -> u256 { 7 } }
    }
}

impl<T: Allowed> Label<T> for Subject<T> with (Writer<T>)

const fn answer() -> u256 {
    let value: Bounded<u256> = Bounded { value: 3 }
    <Subject<u256> as Label<u256>>::consume(value)
}
"#;
    let file = prepare_and_check_standalone(&mut db, "symbolic_interface_bounds", symbolic);
    assert_eq!(eval_const(&db, file, "answer"), "7");
}

#[test]
fn shared_derive_preparation_uses_the_active_roots_on_a_warm_database() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_package(
        &root.join("leaf"),
        "leaf",
        &[],
        &[(
            "src/lib.fe",
            r#"
unsafe const fn raw() -> u256 { 7 }
pub const fn through() -> u256 { unsafe { raw() } }
pub const VALUE: u256 = through()
"#,
        )],
    );
    let shared_source = r#"
use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait Tag {
    type Output
    const fn tag() -> u256
}
pub struct Subject {}
struct Provider {}
impl Derive<trait Tag> for Provider {
    const fn interface(_ subject: Type) -> Code<Item> {
        if READ == 7 {
            quote { type Output = u8 }
        } else {
            quote { type Output = u16 }
        }
    }

    const fn derive(_ subject: Type) -> Code<Item> {
        if READ == 7 {
            quote { const fn tag() -> u256 { 7 } }
        } else {
            quote { const fn tag() -> u256 { 9 } }
        }
    }
}

impl Tag for Subject with (Provider)
"#;
    let application = r#"
use shared::{Subject, Tag}

const fn seven() -> u8 { 7 }
pub const fn answer() -> u256 {
    let _: <Subject as Tag>::Output = seven()
    <Subject as Tag>::tag()
}
"#;
    let a = write_package(
        &root.join("application_a"),
        "application_a",
        &[("shared", "../shared")],
        &[("src/lib.fe", application)],
    );
    let b = write_package(
        &root.join("application_b"),
        "application_b",
        &[("shared", "../shared")],
        &[("src/lib.fe", application)],
    );
    let c = write_package(
        &root.join("application_c"),
        "application_c",
        &[("shared", "../shared")],
        &[("src/lib.fe", application)],
    );
    let other = write_package(
        &root.join("unrelated"),
        "unrelated",
        &[("leaf", "../leaf")],
        &[("src/lib.fe", "pub const fn safe() -> u256 { 3 }")],
    );
    std::fs::write(
        root.join("application_a/fe.toml"),
        "[ingot]\nname = \"application_a\"\nversion = \"0.1.0\"\n\n[dependencies]\nshared = { path = \"../shared\", allow_unsafe = true }\n",
    )
    .unwrap();

    for read in ["leaf::through()", "leaf::VALUE"] {
        let shared_text = shared_source.replace("READ", read);
        let shared = write_package(
            &root.join("shared"),
            "shared",
            &[("leaf", "../leaf")],
            &[("src/lib.fe", &shared_text)],
        );
        std::fs::write(
            root.join("shared/fe.toml"),
            "[ingot]\nname = \"shared\"\nversion = \"0.1.0\"\n\n[dependencies]\nleaf = { path = \"../leaf\", allow_unsafe = true }\n",
        )
        .unwrap();
        let shared_file = shared.join("src/lib.fe").unwrap();
        let check = |db: &mut DriverDataBase, roots: &[Url], allow, scenario: &str| {
            let result = prepare_ingots(db, roots);
            let source = db.workspace().get(db, &shared_file).unwrap();
            let plans = common::generation::plans_for(db, source, common::ingot::Stage::Prepared);
            if allow {
                assert!(
                    result.unwrap_or_else(|error| panic!(
                        "{read}, {scenario}: {}",
                        error.located(db)
                    )),
                    "{read}, {scenario}: dependency derive was not prepared",
                );
                assert!(plans.is_some(), "{read}, {scenario}: no published derive");
                let errors = collect_ingot_diagnostics(db, &a);
                assert!(errors.is_empty(), "{read}, {scenario}: {errors}");
                let file = db
                    .workspace()
                    .get(db, &a.join("src/lib.fe").unwrap())
                    .unwrap();
                assert_eq!(eval_const(db, file, "answer"), "7", "{read}, {scenario}");
            } else {
                let error = result.expect_err("the active application did not grant trust");
                let report = error.located(db);
                let header = error
                    .individual_errors()
                    .find(|diagnostic| {
                        diagnostic.file == shared_file && diagnostic.cause.contains("leaf")
                    })
                    .unwrap_or_else(|| panic!("{read}, {scenario}: {report}"));
                let range = header.range();
                let start = usize::from(range.start());
                assert!(
                    shared_text[start..].starts_with("impl Tag for Subject with"),
                    "{read}, {scenario}: trust fault must mark the derive header\n{report}",
                );
                if roots.len() > 1 {
                    assert!(
                        header.cause.contains("application_b"),
                        "{read}, {scenario}: {report}"
                    );
                }
                assert!(
                    plans.is_none(),
                    "{read}, {scenario}: rejected plan was published"
                );
            }
        };

        for (first, second) in [(&a, &b), (&b, &a)] {
            let mut db = new_db();
            assert!(!init_ingot(&mut db, first));
            check(
                &mut db,
                std::slice::from_ref(first),
                first == &a,
                "only the first root loaded",
            );

            assert!(!init_ingot(&mut db, second));
            check(
                &mut db,
                std::slice::from_ref(second),
                second == &a,
                "second root alone",
            );
            check(
                &mut db,
                std::slice::from_ref(first),
                first == &a,
                "first root alone again",
            );
            check(
                &mut db,
                &[first.clone(), second.clone()],
                false,
                "joint preparation",
            );

            assert!(!init_ingot(&mut db, &other));
            check(
                &mut db,
                &[a.clone(), other.clone()],
                true,
                "trusted and unrelated active roots",
            );
            check(
                &mut db,
                std::slice::from_ref(&b),
                false,
                "untrusted after a success",
            );
            check(
                &mut db,
                std::slice::from_ref(&a),
                true,
                "trusted after the untrusted check",
            );

            assert!(!init_ingot(&mut db, &c));
            for denied in [[&b, &c], [&c, &b]] {
                let roots = denied.map(|root| root.clone());
                let error = prepare_ingots(&mut db, &roots)
                    .expect_err("neither active application granted trust");
                let report = error.located(&db);
                let denials: Vec<_> = error
                    .individual_errors()
                    .filter(|error| {
                        error.file == shared_file
                            && error.authored_diagnostic().is_some_and(|diagnostic| {
                                diagnostic.error_code
                                    == common::diagnostics::GlobalErrorCode::new(
                                        common::diagnostics::DiagnosticPass::SemanticAccess,
                                        15,
                                    )
                            })
                    })
                    .collect();
                assert_eq!(denials.len(), 2, "{read}: {report}");
                for application in ["application_b", "application_c"] {
                    assert_eq!(
                        denials
                            .iter()
                            .filter(|denial| {
                                let start = usize::from(denial.range().start());
                                shared_text[start..].starts_with("impl Tag for Subject with")
                                    && denial.authored_diagnostic().is_some_and(|diagnostic| {
                                        diagnostic.message.contains(application)
                                            && diagnostic.message.contains("leaf")
                                    })
                            })
                            .count(),
                        1,
                        "{read}, {application}: {report}",
                    );
                }
                let source = db.workspace().get(&db, &shared_file).unwrap();
                assert!(
                    common::generation::plans_for(&db, source, common::ingot::Stage::Prepared)
                        .is_none(),
                    "{read}: rejected plan was published",
                );
                check(
                    &mut db,
                    std::slice::from_ref(&a),
                    true,
                    "trusted after both applications refused",
                );
            }
        }
    }
}

#[test]
fn derive_type_evidence_is_checked_before_advancing_the_stage() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_package(
        &root.join("leaf"),
        "leaf",
        &[],
        &[(
            "src/lib.fe",
            r#"unsafe const fn raw() -> usize { 7 }
pub const fn through() -> usize { unsafe { raw() } }
pub const VALUE: usize = through()
pub const SAFE: usize = 7
"#,
        )],
    );

    let provider = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait Tag {
    type Output
    const fn tag() -> u256
}
pub struct Guarded<const N: usize> where N == leaf::SOURCE {}
pub struct Writer {}
pub struct Bounded<const N: usize> where N == leaf::SOURCE {}
pub struct Defaulted<const N: usize = leaf::SOURCE> {}
pub struct Proof<const N: usize> {}
trait Holds<T> {}
struct Choice<const N: usize> {}
impl<const N: usize> Holds<Bounded<N>> for Choice<N> {}

impl<const N: usize> Derive<trait Tag> for Guarded<N> {
    const fn interface(_ input: Type) -> Code<Item> {
        assert(false)
        quote { type Output = u8 }
    }
    const fn derive(_ input: Type) -> Code<Item> { quote { const fn tag() -> u256 { 7 } } }
}

impl Derive<trait Tag> for Writer {
    const fn interface(_ input: Type) -> Code<Item> {
        quote { type Output = Bounded<7> }
    }
    const fn derive(_ input: Type) -> Code<Item> {
        assert(false)
        quote { const fn tag() -> u256 { 7 } }
    }
}

impl<const N: usize> Derive<trait Tag> for Defaulted<N> {
    const fn interface(_ input: Type) -> Code<Item> {
        assert(false)
        quote { type Output = u8 }
    }
    const fn derive(_ input: Type) -> Code<Item> { quote { const fn tag() -> u256 { 7 } } }
}

impl<const N: usize> Derive<trait Tag> for Proof<N> where Choice<N>: Holds<Bounded<N>> {
    const fn interface(_ input: Type) -> Code<Item> {
        assert(false)
        quote { type Output = u8 }
    }
    const fn derive(_ input: Type) -> Code<Item> { quote { const fn tag() -> u256 { 7 } } }
}
"#;

    for (writer, source, grant, expected) in [
        ("Guarded<7>", "VALUE", false, "16-0015"),
        ("Guarded<7>", "VALUE", true, "assertion failed"),
        ("Guarded<7>", "SAFE", false, "assertion failed"),
        (
            "Guarded<8>",
            "VALUE",
            false,
            "const requirement is not satisfied",
        ),
        ("Proof<7>", "VALUE", false, "16-0015"),
        ("Proof<7>", "VALUE", true, "assertion failed"),
        ("Proof<7>", "SAFE", false, "assertion failed"),
        (
            "Proof<8>",
            "VALUE",
            false,
            "const requirement is not satisfied",
        ),
        ("Writer", "VALUE", false, "16-0015"),
        ("Writer", "VALUE", true, "assertion failed"),
        ("Writer", "SAFE", false, "assertion failed"),
        ("Defaulted", "VALUE", false, "16-0015"),
        ("Defaulted", "VALUE", true, "assertion failed"),
        ("Defaulted", "SAFE", false, "assertion failed"),
        ("Defaulted<7>", "VALUE", false, "assertion failed"),
    ] {
        let provider_source = provider.replace("SOURCE", source);
        write_package(
            &root.join("provider"),
            "provider",
            &[("leaf", "../leaf")],
            &[("src/lib.fe", &provider_source)],
        );
        std::fs::write(
            root.join("provider/fe.toml"),
            "[ingot]\nname = \"provider\"\nversion = \"0.1.0\"\n[dependencies]\nleaf = { path = \"../leaf\", allow_unsafe = true }\n",
        )
        .unwrap();
        let app = format!(
            "use provider::{{Tag, {}}}\nstruct Subject {{}}\nimpl Tag for Subject with ({writer})\n",
            writer.split('<').next().unwrap()
        );
        let app_url = write_package(
            &root.join("app"),
            "app",
            &[("provider", "../provider")],
            &[("src/lib.fe", &app)],
        );
        if grant {
            std::fs::write(
                root.join("app/fe.toml"),
                "[ingot]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nprovider = { path = \"../provider\", allow_unsafe = true }\n",
            )
            .unwrap();
        }
        let mut db = new_db();
        assert!(!init_ingot(&mut db, &app_url));
        let error = prepare_ingots(&mut db, std::slice::from_ref(&app_url))
            .expect_err("the gate or the following sentinel must fail");
        let report = error.located(&db);
        let case = || format!("{writer}, {source}, grant={grant}: {report}");
        if expected == "16-0015" {
            let denials: Vec<_> = error
                .individual_errors()
                .filter_map(GenerationError::authored_diagnostic)
                .filter(|diag| diag.error_code.to_string() == expected)
                .collect();
            assert_eq!(denials.len(), 1, "{}", case());
            assert!(denials[0].message.contains("leaf"), "{}", case());
            assert!(!report.contains("assertion failed"), "{}", case());
        } else if expected == "assertion failed" {
            assert!(report.contains(expected), "{}", case());
            assert!(!report.contains("16-0015"), "{}", case());
        } else {
            let failures = error
                .individual_errors()
                .filter(|error| {
                    error.authored_diagnostic().map_or_else(
                        || error.cause.contains(expected),
                        |diagnostic| diagnostic.message == expected,
                    )
                })
                .count();
            assert_eq!(failures, 1, "{}", case());
            assert!(!report.contains("assertion failed"), "{}", case());
        }
        let source = db
            .workspace()
            .get(&db, &app_url.join("src/lib.fe").unwrap())
            .unwrap();
        assert!(
            common::generation::plans_for(&db, source, common::ingot::Stage::Prepared).is_none()
        );
    }
}

#[test]
fn quoted_patterns_choose_a_match_or_binding_in_the_writers_scope() {
    let writer = r#"
mod writer {
    use core::meta::{Code, Expr}
    const ZERO: u256 = 0
    const input: u256 = 70
    enum Signal { On, Off }
    use Signal::On
    struct Payload { pub value: (u256, u256) }
"#;
    let provider = r#"
use core::derive::Derive
use core::meta::{Code, Item, Type}

const ZERO: u256 = 7
const keep: u256 = 90
const input: u256 = 80

trait Classify { const fn classify(_ input: u256) -> u256 }
struct Subject {}
struct Provider {}
impl Derive<trait Classify> for Provider {
    const fn derive(_ ty: Type) -> Code<Item> {
        let fragment = writer::fragment()
        quote { const fn classify(_ input: u256) -> u256 { ${fragment} } }
    }
}
impl Classify for Subject with (Provider)
"#;

    let witness = r#"
const fn answer() -> bool {
    let zero = <Subject as Classify>::classify(0)
    let seven = <Subject as Classify>::classify(7)
    zero == 100 && seven == 212 && zero == writer::authored(0) && seven == writer::authored(7)
}
"#;
    let good = r#"{
        let keep: u256 = 5
        let signal = if input == 0 { Signal::On } else { Signal::Off }
        let adjustment = match signal {
            On => 0 as u256,
            Signal::Off => input,
        }
        let record = Payload { value: (input, keep) }
        match record {
            Payload { value: (ZERO, _) } => 100,
            Payload { value: (other, carry) } => 200 + other + carry + adjustment - input,
        }
    }"#;
    let mut db = new_db();
    let source = format!(
        "{provider}{writer}\n    pub const fn fragment() -> Code<Expr> {{ quote(input) {{ {good} }} }}\n    pub const fn authored(_ input: u256) -> u256 {{ {good} }}\n}}\n{witness}"
    );
    let file = prepare_and_check_standalone(&mut db, "writer_pattern_roles", &source);
    assert_eq!(eval_const(&db, file, "answer"), "true");

    for (tag, expression, code, quoted_site) in [
        (
            "nonexhaustive",
            "match input { ZERO => 100 }",
            "8-0034",
            "match input",
        ),
        (
            "refutable",
            "{\n                let ZERO: u256 = input\n                5\n            }",
            "8-0101",
            "ZERO: u256 = input",
        ),
    ] {
        // Give the written twin and the generated body independent files so a
        // failure from one cannot stand in for a missing diagnostic in the other.
        let authored = format!(
            "{writer}    pub const fn authored(_ input: u256) -> u256 {{\n        {expression}\n    }}\n}}\n"
        );
        let ordinary = load_standalone(&mut db, &format!("{tag}_ordinary"), &authored);
        let ordinary_diagnostics = collect_file_diagnostics(&db, ordinary);
        assert_eq!(
            ordinary_diagnostics
                .matches(&format!("error[{code}]"))
                .count(),
            1,
            "{ordinary_diagnostics}"
        );

        let generated = format!(
            "{provider}{writer}    pub const fn fragment() -> Code<Expr> {{\n        quote(input) {{\n            {expression}\n        }}\n    }}\n}}\n"
        );
        let tag = format!("{tag}_quoted");
        let offset = generated.find(quoted_site).unwrap();
        let line = generated[..offset].lines().count();
        let column = offset - generated[..offset].rfind('\n').unwrap();
        let file = load_standalone(&mut db, &tag, &generated);
        assert!(prepare_file(&mut db, file).unwrap());
        let diagnostics = collect_file_diagnostics(&db, file);
        assert_eq!(diagnostics.matches("error[").count(), 1, "{diagnostics}");
        assert_eq!(
            diagnostics.matches(&format!("error[{code}]")).count(),
            1,
            "{diagnostics}"
        );
        assert!(
            diagnostics.contains(&format!("{tag}.fe:{line}:{column}")),
            "{diagnostics}"
        );
    }
}

#[test]
fn family_refusal_labels_the_matching_local_provider() {
    use std::fmt::Write;

    let preamble = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}
type Identity<T> = T
type Word = Identity<u256>
pub trait Sized2<const N: Word> { const fn n() -> u256 }
struct P1 {}
struct P2 {}
struct S1 {}
struct S2 {}
"#;
    let mut db = new_db();
    for (providers, requests, use_aliases, shared_receiver, generic) in [
        (&[0][..], &[0][..], false, false, false),
        (&[0, 1][..], &[0, 1][..], false, false, false),
        (&[1, 0][..], &[0, 1][..], false, false, false),
        (&[0, 1][..], &[1, 0][..], true, false, false),
        (&[1, 0][..], &[1, 0][..], true, true, false),
        (&[1][..], &[0][..], false, true, false),
        (&[0][..], &[0][..], false, true, true),
        (&[1, 0][..], &[1, 0][..], true, true, true),
    ] {
        let subjects = [
            ("P1", "S1", "Alias1", 3),
            (if shared_receiver { "P1" } else { "P2" }, "S2", "Alias2", 4),
        ];
        let mut source = if generic {
            preamble.replace("struct P1 {}", "struct P1<T> {}")
        } else {
            preamble.to_owned()
        };
        let mut headers = [(0, 0); 2];
        for &index in providers {
            let (provider, _, alias, value) = subjects[index];
            let impl_params = if generic { "<T>" } else { "" };
            let receiver_args = if generic { "<T>" } else { "" };
            let header = format!(
                "impl{impl_params} Derive<trait Sized2<{value}>> for {provider}{receiver_args}"
            );
            headers[index] = (source.len(), source.len() + header.len());
            writeln!(source, "{header} {{\n    const fn derive(_ ty: Type) -> Code<Item> {{ quote {{ const fn n() -> u256 {{ {value} }} }} }}\n}}").unwrap();
            if use_aliases {
                let args = if generic { "<u8>" } else { "" };
                writeln!(source, "type {alias} = {provider}{args}").unwrap();
            }
        }
        let mut requested_at = [0; 2];
        let mut unmatched = 0;
        for &index in requests {
            let (provider, subject, alias, value) = subjects[index];
            let written = if use_aliases {
                alias.to_owned()
            } else if generic {
                format!("{provider}<u8>")
            } else {
                provider.to_owned()
            };
            requested_at[index] = source.len();
            unmatched += usize::from(!providers.contains(&index));
            writeln!(
                source,
                "impl Sized2<{value}> for {subject} with ({written})"
            )
            .unwrap();
        }
        source.push_str("fn unrelated() -> u256 { false }\n");

        let file = load_standalone(&mut db, "family_provider_ownership", &source);
        let failure = prepare_file(&mut db, file).expect_err("the family cannot form");
        let report = failure.located(&db);
        assert!(!report.contains("19-0000"), "{report}");
        assert_eq!(report.matches("error[8-0000]").count(), 1, "{report}");
        let family: Vec<_> = GenerationError::merged_errors([&failure])
            .iter()
            .flat_map(|error| error.complete_diagnostics(&db))
            .filter(|diag| diag.error_code.to_string() == "3-0098")
            .collect();
        assert_eq!(family.len(), providers.len() + unmatched, "{report}");
        for &index in providers {
            let (start, end) = headers[index];
            let diagnostic = family.iter().find(|diag| {
                diag.first_span().is_some_and(|span| {
                    span.file == file && (start..end).contains(&usize::from(span.range.start()))
                })
            });
            let diagnostic = diagnostic.unwrap_or_else(|| panic!("{report}"));
            let labels: Vec<_> = diagnostic
                .sub_diagnostics
                .iter()
                .filter(|label| label.message == "derive requested here")
                .map(|label| {
                    let span = label.span.as_ref().unwrap();
                    (span.file, usize::from(span.range.start()))
                })
                .collect();
            let expected = requests
                .contains(&index)
                .then_some((file, requested_at[index]));
            assert_eq!(labels, expected.into_iter().collect::<Vec<_>>(), "{report}");
        }
        assert!(db.generation_inputs().is_empty(&db));
    }
}

#[test]
fn overlapping_providers_share_the_ordinary_conflict() {
    let source = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}
trait Tag { fn tag() -> u8 }
struct Via<T> {}
impl<T> Derive<trait Tag> for Via<T> {
    const fn derive(_ ty: Type) -> Code<Item> { quote { fn tag() -> u8 { 1 } } }
}
impl Derive<trait Tag> for Via<u8> {
    const fn derive(_ ty: Type) -> Code<Item> { quote { fn tag() -> u8 { 2 } } }
}

struct First {}
impl Tag for First with (Via<u8>)
struct Second {}
impl Tag for Second with (Via<u8>)
fn unrelated() -> u256 { false }
"#;
    let mut db = new_db();
    let file = load_standalone(&mut db, "shared_provider_overlap", source);
    let failure = prepare_file(&mut db, file).expect_err("an overlap cannot publish");
    let report = failure.located(&db);
    assert_eq!(report.matches("error[5-0001]").count(), 1, "{report}");
    assert_eq!(report.matches("error[8-0000]").count(), 1, "{report}");
    assert!(!report.contains("19-0000"), "{report}");
    let conflict = GenerationError::merged_errors([&failure])
        .iter()
        .flat_map(|error| error.complete_diagnostics(&db))
        .find(|diag| diag.error_code.to_string() == "5-0001")
        .expect("the ordinary provider conflict");
    let request_starts: Vec<_> = conflict
        .sub_diagnostics
        .iter()
        .filter(|label| label.message == "derive requested here")
        .map(|label| {
            let span = label.span.as_ref().unwrap();
            assert_eq!(span.file, file);
            usize::from(span.range.start())
        })
        .collect();
    assert_eq!(
        request_starts,
        [
            source.find("impl Tag for First").unwrap(),
            source.find("impl Tag for Second").unwrap()
        ],
        "{report}"
    );
    assert!(db.generation_inputs().is_empty(&db));
}

/// A provider type with one refused-family header per bound in `bounds`, and
/// one request through `Via<u8>`. The traits `A`, `B` and `C` hold for `u8`;
/// `Excluded` holds only for `u16`.
fn refused_providers_source(bounds: &[&str]) -> String {
    let mut source = String::from(
        r#"use core::derive::Derive
use core::meta::{Code, Item, Type}
type Identity<T> = T
type Word = Identity<u256>
pub trait Value<const N: Word> { const fn n() -> u256 }
pub trait A {}
pub trait B {}
pub trait C {}
pub trait Excluded {}
impl A for u8 {}
impl B for u8 {}
impl C for u8 {}
impl Excluded for u16 {}
pub struct Via<T> {}
"#,
    );
    for (index, bound) in bounds.iter().enumerate() {
        source.push_str(&format!(
            "impl<T: {bound}> Derive<trait Value<3>> for Via<T> {{\n    const fn derive(_ ty: Type) -> Code<Item> {{ quote {{ const fn n() -> u256 {{ {index} }} }} }}\n}}\n"
        ));
    }
    source.push_str(
        "pub struct S {}\nimpl Value<3> for S with (Via<u8>)\nfn unrelated() -> u256 { false }\n",
    );
    source
}

/// The rendered report of a refused-family request that several providers
/// match: one ambiguity at the request, carrying the refusal as its reason and
/// naming exactly the matched providers, and each provider header keeping its
/// own refusal.
fn refused_ambiguity_report(name: &str, bounds: &[&str], matched: &[&str]) {
    let source = refused_providers_source(bounds);
    let mut db = new_db();
    let file = load_standalone(&mut db, name, &source);
    let failure =
        prepare_file(&mut db, file).expect_err("an ambiguous refused request cannot publish");
    let report = failure.located(&db);
    let blocks: Vec<&str> = report.split("error[").skip(1).collect();
    let ambiguity: Vec<_> = blocks
        .iter()
        .filter(|block| block.starts_with("19-0001"))
        .collect();
    assert_eq!(ambiguity.len(), 1, "{report}");
    let ambiguity = ambiguity[0];
    let request_line = source
        .lines()
        .position(|line| line.starts_with("impl Value<3> for S"))
        .unwrap()
        + 1;
    assert!(
        ambiguity.contains(&format!(":{request_line}:")),
        "the ambiguity is reported at the request: {report}"
    );
    assert_eq!(
        ambiguity
            .matches("matching provider implementation")
            .count(),
        matched.len(),
        "{report}"
    );
    for bound in bounds {
        assert_eq!(
            ambiguity.contains(&format!("impl<T: {bound}> Derive<trait")),
            matched.contains(bound),
            "candidate {bound}: {report}"
        );
    }
    assert!(
        ambiguity.contains("is refused") && ambiguity.contains("not supported"),
        "the refusal is the reason: {report}"
    );
    assert!(!report.contains("19-0000"), "{report}");
    // Every provider header keeps its own refusal; the request has none.
    let refusals: Vec<_> = blocks
        .iter()
        .filter(|block| block.starts_with("3-0098"))
        .collect();
    assert_eq!(refusals.len(), bounds.len(), "{report}");
    assert!(
        refusals
            .iter()
            .all(|block| !block.contains("derive requested")),
        "{report}"
    );
    assert_eq!(report.matches("error[8-0000]").count(), 1, "{report}");
    assert!(db.generation_inputs().is_empty(&db));
}

#[test]
fn refused_formation_with_two_matching_providers_is_one_ambiguity() {
    refused_ambiguity_report("refused_two_matching", &["A", "B"], &["A", "B"]);
}

#[test]
fn refused_ambiguity_names_a_third_matching_provider() {
    refused_ambiguity_report("refused_three_matching", &["A", "B", "C"], &["A", "B", "C"]);
}

#[test]
fn refused_ambiguity_leaves_out_a_provider_whose_condition_fails() {
    refused_ambiguity_report("refused_one_excluded", &["A", "B", "Excluded"], &["A", "B"]);
}

#[test]
fn computed_names_have_static_quote_slots() {
    use common::generation::{FrozenCode, FrozenHoleValue};
    use hir::analysis::semantic::SemConstValue;

    let mut db = new_db();
    let valid = r#"
use core::meta::{Code, Ident, Item, ident_of}
type Name = Ident
const fn template(_ name: Name, _ arg: Ident) -> Code<Item> {
    quote {
        pub struct ${name} { pub value: u256 }
        pub trait Reader {
            fn read(self, _ ${arg}: ${name}) -> u256
        }
        impl ${name} {
            pub const fn read(_ ${arg}: u256) -> u256 { ${arg} }
        }
    }
}
const fn make() -> Code<Item> {
    template(ident_of([80, 97, 99, 107, 101, 116]), ident_of([120]))
}
"#;
    let file = load_standalone(&mut db, "valid_computed_quote_names", valid);
    let diagnostics = collect_file_diagnostics(&db, file);
    assert!(diagnostics.is_empty(), "{diagnostics}");

    let owner = BodyOwner::Func(find_func(&db, file, "make"), None);
    let result = eval_body_owner_const_with_args(
        &db,
        owner,
        GenericSubst::for_body_owner(&db, owner, Vec::new()),
        Vec::new(),
    );
    let EvalOutcome::Ready(value) = result.outcome else {
        panic!(
            "could not evaluate the item quotation: {:?}",
            result.outcome
        );
    };
    let SemConstValue::ItemCode { code, .. } = value.value(&db) else {
        panic!("expected evaluated item code");
    };
    let FrozenCode::Template { holes, .. } = code.freeze(&db, None).unwrap().0 else {
        panic!("expected a frozen item template");
    };
    let spellings: Vec<_> = holes
        .iter()
        .map(|hole| match hole {
            FrozenHoleValue::Ident(name) => {
                assert!(name.operation.is_some());
                assert_eq!(name.interval, Some((0, name.spelling.len())));
                name.spelling.as_str()
            }
            unexpected => panic!("expected a frozen identifier, got {unexpected:?}"),
        })
        .collect();
    assert_eq!(spellings, ["Packet", "x", "Packet", "Packet", "x", "x"]);
    drop(result);

    for (name, declaration) in [
        ("declaration", "struct ${bad} {}"),
        ("parameter", "fn f(_ ${bad}: u256) {}"),
        ("path", "fn f() { super::${bad} }"),
        ("argument_label", "fn f() { g(${bad}: 0) }"),
    ] {
        let source = format!(
            "use core::meta::{{Code, Item}}\nconst fn unused(_ bad: u256) -> Code<Item> {{ quote {{ {declaration} }} }}\n"
        );
        let file = load_standalone(&mut db, name, &source);
        let diagnostics = collect_file_diagnostics(&db, file);
        assert_eq!(
            diagnostics
                .matches("name quotation hole requires a `core::meta::Ident` splice")
                .count(),
            1,
            "{diagnostics}"
        );
        assert_eq!(diagnostics.matches("error[").count(), 1, "{diagnostics}");
    }
}

/// A constant that a provider generates is judged where the request is
/// written, with the request's grants. The generated member is the request's
/// own, so no second denial lands on it, and a denial of another declaration
/// does not stand in for it.
#[test]
fn a_provider_generated_constant_that_runs_unsafe_code_is_denied_once_at_the_request() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_package(
        &root.join("u"),
        "u",
        &[],
        &[(
            "src/lib.fe",
            "unsafe const fn raw() -> usize { 4 }\npub const fn peek() -> usize { unsafe { raw() } }\n",
        )],
    );
    write_package(
        &root.join("provider"),
        "provider",
        &[("u", "../u")],
        &[(
            "src/lib.fe",
            r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait Measure {
    const SIZE: usize
}

pub struct Measured {}

impl Derive<trait Measure> for Measured {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote { const SIZE: usize = u::peek() }
    }
}
"#,
        )],
    );
    let app = "use provider::{Measure, Measured}\npub struct Subject {}\nimpl Measure for Subject with (Measured)\n";
    for grant in [false, true] {
        let allow = if grant { ", allow_unsafe = true" } else { "" };
        let app_dir = root.join("app");
        std::fs::create_dir_all(app_dir.join("src")).unwrap();
        std::fs::write(
            app_dir.join("fe.toml"),
            format!(
                "[ingot]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nprovider = {{ path = \"../provider\", allow_unsafe = true }}\nu = {{ path = \"../u\"{allow} }}\n"
            ),
        )
        .unwrap();
        std::fs::write(app_dir.join("src/lib.fe"), app).unwrap();
        let app_url = Url::from_directory_path(app_dir.canonicalize().unwrap()).unwrap();
        let mut db = new_db();
        assert!(!init_ingot(&mut db, &app_url));
        let report = match prepare_ingots(&mut db, std::slice::from_ref(&app_url)) {
            Ok(_) => collect_ingot_diagnostics(&db, &app_url),
            Err(error) => error.located(&db),
        };
        if grant {
            assert_eq!(report, "", "grant: {report}");
        } else {
            let denials: Vec<_> = report
                .lines()
                .filter(|line| line.starts_with("error[16-0015]"))
                .collect();
            assert_eq!(denials.len(), 1, "no grant: {report}");
            assert!(denials[0].contains("`u`"), "no grant: {report}");
            // The request header is the last line of the program.
            assert!(report.contains("src/lib.fe:3:1"), "no grant: {report}");
        }
    }
}
