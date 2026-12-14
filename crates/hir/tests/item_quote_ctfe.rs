use common::generation::{FrozenCode, FrozenHoleValue, FrozenScalar};
use fe_hir::{
    analysis::{
        diagnostics::DiagnosticVoucher,
        semantic::{
            CtfeConfig, CtfeError, EvalFailure, EvalOutcome, GenericSubst, SemConstScalar,
            SemConstValue, const_computation_for_instance, eval_body_owner_const,
            eval_body_owner_const_with_args, force_const_computation,
            identity_semantic_instance_key,
        },
        ty::{
            corelib::resolve_lib_type_path,
            ty_check::{BodyOwner, check_func_body},
        },
    },
    core::meta::{TypeHandle, type_handle_argument},
    hir_def::Func,
    test_db::{HirAnalysisTestDb, find_func, format_diagnostics},
};

fn format_body_diags<'db>(db: &'db HirAnalysisTestDb, func: Func<'db>) -> String {
    let vouchers: Vec<Box<dyn DiagnosticVoucher + 'db>> = check_func_body(db, func)
        .0
        .iter()
        .cloned()
        .map(|diag| Box::new(diag) as Box<dyn DiagnosticVoucher + 'db>)
        .collect();
    format_diagnostics(db, &vouchers)
}
use parser::ast::prelude::*;

#[test]
fn reflected_count_becomes_an_item_template_in_ctfe() {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(
        "item_provider.fe".into(),
        r#"
use core::meta::{Code, Item, Type, field_count}

struct Pair {
    first: u256,
    second: bool,
}

const fn make(_ subject: Type) -> Code<Item> {
    let n = field_count(subject)
    quote {
        fn generated_count() -> usize { ${n} }
    }
}
"#,
    );
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);
    let func = find_func(&db, module, "make");
    let owner = BodyOwner::Func(func, None);
    let target = resolve_lib_type_path(&db, func.scope(), "Pair").unwrap();
    let subject = TypeHandle::for_subject(&db, target, func.scope()).unwrap();
    let argument = type_handle_argument(&db, subject).unwrap();
    let outcome = eval_body_owner_const_with_args(
        &db,
        owner,
        GenericSubst::for_body_owner(&db, owner, vec![]),
        vec![argument],
    )
    .outcome;
    let EvalOutcome::Ready(value) = outcome else {
        panic!("{outcome:?}");
    };
    let SemConstValue::ItemCode { code, .. } = value.value(&db) else {
        panic!("{value:?}");
    };
    assert_eq!(code.producer().owner(&db), owner);
    assert_eq!(code.holes().len(), 1);
    assert!(matches!(
        code.holes()[0].value(&db),
        SemConstValue::Scalar {
            value: SemConstScalar::Int { value },
            ..
        } if value.to_string() == "2"
    ));
    let quote = code.syntax(&db).unwrap();
    assert!(
        quote
            .syntax()
            .text()
            .to_string()
            .contains("generated_count")
    );
    assert!(
        !module.all_funcs(&db).iter().any(|f| f
            .name(&db)
            .to_opt()
            .is_some_and(|name| name.data(&db) == "generated_count")),
        "quoted output must not enter the authored input view"
    );
}

#[test]
fn quotation_checks_category_and_rejects_variant_and_field_in_type_slot() {
    let mut db = HirAnalysisTestDb::default();
    let source = r#"
use core::meta::{Code, Item, Expr, Type, Field, Variant}

const fn bad_kind() -> Code<Item> {
    quote { 42 }
}

const fn bad_variant_type(_ v: Variant) -> Code<Item> {
    quote {
        fn f(_ x: ${v}) {}
    }
}

const fn bad_field_type(_ f: Field) -> Code<Item> {
    quote {
        fn g(_ x: ${f}) {}
    }
}

const fn ok_type_splice(_ t: Type) -> Code<Item> {
    quote {
        fn h(_ x: ${t}) {}
    }
}

const fn bad_item_splices(_ first: Code<Expr>, _ second: Code<Expr>) -> Code<Item> {
    quote {
        ${first}
        ${second}
    }
}

const fn ok_item_splice(_ item: Code<Item>) -> Code<Item> {
    quote { ${item} }
}

const fn ok_body_splice(_ expr: Code<Expr>) -> Code<Item> {
    quote { fn value() -> u256 { ${expr} } }
}

const fn local_quote_const() -> u256 {
    let _: Code<Expr> = quote { 1 + 2 }
    7
}

fn runtime_calls_local_quote() -> u256 {
    local_quote_const()
}
"#;
    let file = db.new_stand_alone("bad_quotes.fe".into(), source);
    let (module, _) = db.top_mod(file);

    let kind_diags = format_body_diags(&db, find_func(&db, module, "bad_kind"));
    assert!(
        kind_diags.contains("this quotation is `Code<Expr>` code, but `Code<Item>` is expected"),
        "{kind_diags}"
    );

    let variant_diags = format_body_diags(&db, find_func(&db, module, "bad_variant_type"));
    assert!(
        variant_diags.contains(
            "type quotation hole requires a `core::meta::Type` splice or a `Code<Ty>` splice"
        ),
        "{variant_diags}"
    );

    let field_diags = format_body_diags(&db, find_func(&db, module, "bad_field_type"));
    assert!(
        field_diags.contains(
            "type quotation hole requires a `core::meta::Type` splice or a `Code<Ty>` splice"
        ),
        "{field_diags}"
    );

    assert!(
        check_func_body(&db, find_func(&db, module, "ok_type_splice"))
            .0
            .is_empty(),
        "Type splice in type slot must succeed"
    );
    let splice_diags = format_body_diags(&db, find_func(&db, module, "bad_item_splices"));
    assert_eq!(
        splice_diags
            .matches("item quotation hole requires `Code<Item>` splice")
            .count(),
        2,
        "{splice_diags}"
    );
    for name in ["ok_item_splice", "ok_body_splice"] {
        let diags = format_body_diags(&db, find_func(&db, module, name));
        assert!(diags.is_empty(), "{name}: {diags}");
    }

    let runtime_diags = format_body_diags(&db, find_func(&db, module, "runtime_calls_local_quote"));
    assert!(
        runtime_diags.contains("compile-time-only"),
        "runtime call to const fn with local quote must be rejected: {runtime_diags}"
    );
}

#[test]
fn structural_code_constructors_evaluate_and_freeze() {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(
        "structural_code.fe".into(),
        r#"
use core::meta::{
    Code, Expr, Pat, Init, Type, type_of, field, variant, variant_field,
    empty, push_init, construct, construct_variant, type_pat, variant_pat, field_binding,
}

struct Point {
    x: u256,
    y: u256,
}

enum Choice {
    Unit,
    Pair(u256, u256),
}

const fn build_point() -> Code<Expr> {
    let t: Type = type_of<Point>()
    let inits: Code<Init> = push_init(push_init(empty<Init>(), quote { 1 }), quote { 2 })
    construct(t, inits)
}

const fn build_variant_match() -> Code<Expr> {
    let t: Type = type_of<Choice>()
    let v = variant(t, 1)
    let pat: Code<Pat> = variant_pat(v, 0)
    let f0 = field_binding(variant_field(v, 0), 0)
    let f1 = field_binding(variant_field(v, 1), 0)
    let rebuilt = construct_variant(v, push_init(push_init(empty<Init>(), f0), f1))
    let p_pat: Code<Pat> = type_pat(type_of<Point>(), 1)
    let _ = field_binding(field(type_of<Point>(), 0), 1)
    quote {
        match Choice::Unit {
            ${pat} => ${rebuilt},
            _ => Choice::Unit,
        }
    }
}
"#,
    );
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    for name in ["build_point", "build_variant_match"] {
        let owner = BodyOwner::Func(find_func(&db, module, name), None);
        let outcome =
            eval_body_owner_const(&db, owner, GenericSubst::for_body_owner(&db, owner, vec![]))
                .outcome;
        let EvalOutcome::Ready(value) = outcome else {
            panic!("{name}: {outcome:?}");
        };
        let SemConstValue::ItemCode { code, .. } = value.value(&db) else {
            panic!("{name}: {value:?}");
        };
        code.freeze(&db, None)
            .expect("structural code must freeze cleanly");
    }
}

#[test]
fn larger_quotes_and_expanding_quotes_use_single_ctfe_step_budget() {
    for template in [
        format!(
            "quote {{ fn generated() -> u256 {{ {}\n 42 }} }}",
            (0..800)
                .map(|n| format!("let value_{n} = 0\n"))
                .collect::<String>()
        ),
        format!(
            "quote {{ fn generated() -> u256 {{ // {}\n 42 }} }}",
            "x".repeat(4100)
        ),
        format!(
            "quote {{ fn generated() -> bool {{ {} true }} }}",
            (0..65).map(|_| "${true} && ").collect::<String>()
        ),
    ] {
        let mut db = HirAnalysisTestDb::default();
        let source = format!(
            "use core::meta::{{Code, Item}}\nconst fn make() -> Code<Item> {{ {template} }}\n"
        );
        let file = db.new_stand_alone("large_item_provider.fe".into(), &source);
        let (module, _) = db.top_mod(file);
        db.assert_no_diags(module);
        let owner = BodyOwner::Func(find_func(&db, module, "make"), None);
        let outcome =
            eval_body_owner_const(&db, owner, GenericSubst::for_body_owner(&db, owner, vec![]))
                .outcome;
        let EvalOutcome::Ready(value) = outcome else {
            panic!("{outcome:?}");
        };
        let SemConstValue::ItemCode { code, .. } = value.value(&db) else {
            panic!("{value:?}");
        };
        code.freeze(&db, None)
            .expect("the quote fits the CTFE step budget");
    }

    let mut db = HirAnalysisTestDb::default();
    let explode_source = r#"
use core::meta::{Code, Expr, Item}
const fn explode() -> Code<Item> {
    var q: Code<Expr> = quote { 1 + 1 }
    var i: usize = 0
    while i < 20 {
        q = quote { ${q} + ${q} }
        i += 1
    }
    quote {
        fn big() -> u256 {
            ${q}
        }
    }
}
"#;
    let file = db.new_stand_alone("dag_budget.fe".into(), explode_source);
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);
    let owner = BodyOwner::Func(find_func(&db, module, "explode"), None);
    let outcome =
        eval_body_owner_const(&db, owner, GenericSubst::for_body_owner(&db, owner, vec![])).outcome;
    assert!(
        matches!(
            outcome,
            EvalOutcome::Failed(EvalFailure::Ctfe(CtfeError::StepLimitExceeded { .. }))
        ),
        "{outcome:?}"
    );
}

#[test]
fn append_doubling_stops_at_the_local_ctfe_step_limit() {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(
        "append_doubling.fe".into(),
        r#"
use core::meta::{Code, Item, append}

const fn explode() -> Code<Item> {
    var items: Code<Item> = quote { const N: usize = 1 }
    var i: usize = 0
    while i < 64 {
        items = append(items, items)
        i += 1
    }
    items
}
"#,
    );
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    let owner = BodyOwner::Func(find_func(&db, module, "explode"), None);
    let computation =
        const_computation_for_instance(&db, identity_semantic_instance_key(&db, owner), Vec::new());
    let outcome = force_const_computation(
        &db,
        computation,
        CtfeConfig {
            step_limit: 2048,
            ..CtfeConfig::default()
        },
    )
    .outcome;
    assert!(
        matches!(
            outcome,
            EvalOutcome::Failed(EvalFailure::Ctfe(CtfeError::StepLimitExceeded { .. }))
        ),
        "{outcome:?}"
    );
}

#[test]
fn declaration_list_doubling_stops_at_the_local_ctfe_step_limit() {
    for (marker, category, element) in [
        ("Params", "params", "_ x: u8"),
        ("Fields", "fields", "pub x: u8"),
        ("Variants", "variants", "One"),
    ] {
        let source = format!(
            r#"
use core::meta::{{Code, {marker}, append}}

const fn explode() -> Code<{marker}> {{
    var items: Code<{marker}> = quote {category} {{ {element} }}
    var i: usize = 0
    while i < 64 {{
        let doubled = append(items, items)
        items = quote {category} {{ ${{..doubled}} }}
        i += 1
    }}
    items
}}
"#,
        );
        let mut db = HirAnalysisTestDb::default();
        let file = db.new_stand_alone(format!("doubling_{category}.fe").into(), &source);
        let (module, _) = db.top_mod(file);
        db.assert_no_diags(module);

        let owner = BodyOwner::Func(find_func(&db, module, "explode"), None);
        let computation = const_computation_for_instance(
            &db,
            identity_semantic_instance_key(&db, owner),
            Vec::new(),
        );
        let outcome = force_const_computation(
            &db,
            computation,
            CtfeConfig {
                step_limit: 2048,
                ..CtfeConfig::default()
            },
        )
        .outcome;
        assert!(
            matches!(
                outcome,
                EvalOutcome::Failed(EvalFailure::Ctfe(CtfeError::StepLimitExceeded { .. }))
            ),
            "{marker}: {outcome:?}"
        );
    }
}

#[test]
fn append_left_and_balanced_folds_preserve_order() {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(
        "append_folds.fe".into(),
        r#"
use core::meta::{Code, Item, append, empty}

const fn one(_ n: usize) -> Code<Item> {
    quote { const N: usize = ${n} }
}

const fn left() -> Code<Item> {
    var items = empty<Item>()
    var i: usize = 0
    while i < 128 {
        items = append(items, one(i))
        i += 1
    }
    items
}

const fn range(_ start: usize, _ end: usize) -> Code<Item> {
    if end - start == 1 {
        return one(start)
    }
    let mid = (start + end) / 2
    append(range(start, mid), range(mid, end))
}

const fn balanced() -> Code<Item> {
    append(range(0, 128), empty<Item>())
}
"#,
    );
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    let evaluate = |name| {
        let owner = BodyOwner::Func(find_func(&db, module, name), None);
        let computation = const_computation_for_instance(
            &db,
            identity_semantic_instance_key(&db, owner),
            Vec::new(),
        );
        let config = CtfeConfig::default();
        let ready = force_const_computation(&db, computation, config).outcome;
        let EvalOutcome::Ready(value) = ready else {
            panic!("{name}: {ready:?}");
        };
        let SemConstValue::ItemCode { code, .. } = value.value().value(&db) else {
            panic!("{name} must produce item code");
        };
        let frozen = code.freeze(&db, None).expect("the fold must freeze");

        // The public evaluator reports budget exhaustion. Find the smallest
        // successful step budget while rejecting any other failure.
        let (mut low, mut high) = (0, config.step_limit);
        while high - low > 1 {
            let middle = low + (high - low) / 2;
            let outcome = force_const_computation(
                &db,
                computation,
                CtfeConfig {
                    step_limit: middle,
                    ..config
                },
            )
            .outcome;
            match outcome {
                EvalOutcome::Ready(_) => high = middle,
                EvalOutcome::Failed(EvalFailure::Ctfe(error))
                    if matches!(root_error(&error), CtfeError::StepLimitExceeded { .. }) =>
                {
                    low = middle;
                }
                other => panic!("{name} with {middle} steps: {other:?}"),
            }
        }
        (frozen, high)
    };

    fn root_error<'a, 'db>(mut error: &'a CtfeError<'db>) -> &'a CtfeError<'db> {
        while let CtfeError::CalleeError { source, .. } = error {
            error = source;
        }
        error
    }

    let (left, left_steps) = evaluate("left");
    let (balanced, balanced_steps) = evaluate("balanced");
    eprintln!("128 members: left fold {left_steps} steps, balanced fold {balanced_steps} steps");
    assert_eq!(left.kind(), balanced.kind());
    let FrozenCode::Concat { parts: other, .. } = balanced else {
        panic!("expected a balanced list of item fragments");
    };
    let FrozenCode::Concat { parts, .. } = left else {
        panic!("expected an ordered list of item fragments");
    };
    assert_eq!(parts.len(), 128);
    assert!(parts.iter().eq(other.iter()));
    for (index, part) in parts.iter().enumerate() {
        let FrozenCode::Template { holes, .. } = part else {
            panic!("expected a template for member {index}");
        };
        let [
            FrozenHoleValue::Scalar(FrozenScalar::Int {
                negative: false,
                bytes,
                ..
            }),
        ] = holes.as_slice()
        else {
            panic!("expected an unsigned splice for member {index}");
        };
        assert_eq!(
            num_bigint::BigUint::from_bytes_be(bytes),
            num_bigint::BigUint::from(index)
        );
    }
}
