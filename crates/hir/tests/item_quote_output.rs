use common::{
    InputDb,
    generation::{FrozenCode, FrozenCodeKind, FrozenGenerationRequest, RequestSite},
    ingot::Stage,
};
use fe_hir::{
    analysis::{
        semantic::{
            EvalOutcome, GenericSubst, SemConstScalar, SemConstValue, eval_body_owner_const,
            eval_body_owner_const_with_args,
        },
        ty::{
            corelib::{resolve_lib_func_path, resolve_lib_type_path},
            ty_check::BodyOwner,
        },
    },
    core::meta::{TypeHandle, type_handle_argument},
    hir_def::ItemKind,
    test_db::{HirAnalysisTestDb, find_func},
};
use parser::ast::{self, prelude::*};

const SOURCE: &str = "use core::meta::{Code, Item, Type, field_count}\ntrait Out { const fn generated_count() -> u256 }\nmod author {\n use core::meta::{Code, Item, Type, field_count}\n const fn boost(_ n: usize) -> u256 { n as u256 + 40 }\n pub struct Make {}\n pub const fn make(_ target: Type) -> Code<Item> { let n = field_count(target)\n quote { const fn generated_count() -> u256 { boost(${n}) } } }\n}\nfn boost(_ n: usize) -> u256 { 999 }\nstruct Pair { first: u256, second: bool }\nimpl Out for Pair with (author::Make)\n";

fn derive_header_range(
    db: &HirAnalysisTestDb,
    module: fe_hir::hir_def::TopLevelMod<'_>,
) -> parser::TextRange {
    let root = fe_hir::lower::parse_file_impl(db, module).root.clone();
    let root = ast::Root::cast(parser::SyntaxNode::new_root(root)).unwrap();
    root.items()
        .unwrap()
        .into_iter()
        .find_map(|item| match item.kind() {
            Some(ast::ItemKind::ImplTrait(impl_)) if impl_.derive_provider().is_some() => {
                Some(impl_.syntax().text_range())
            }
            _ => None,
        })
        .expect("derive header in source")
}

fn prepare_single_db(db: &mut HirAnalysisTestDb, file: common::file::File) {
    let input_mod = db.top_mod_in(file, Stage::InterfaceInput);
    let diagnostics: Vec<_> = db
        .run_on_top_mod(input_mod)
        .into_iter()
        .map(|diagnostic| diagnostic.to_complete(db).message)
        .collect();
    assert_eq!(diagnostics, ["derive header was not prepared"]);

    let provider = resolve_lib_func_path(db, input_mod.scope(), "author::make").unwrap();
    let target = resolve_lib_type_path(db, input_mod.scope(), "Pair").unwrap();
    let impl_scope = input_mod.all_impl_traits(db)[0].scope();
    let handle = TypeHandle::for_subject(db, target, impl_scope).unwrap();
    let value = type_handle_argument(db, handle).unwrap();
    let owner = BodyOwner::Func(provider, None);
    let outcome = eval_body_owner_const_with_args(
        db,
        owner,
        GenericSubst::for_body_owner(db, owner, vec![]),
        vec![value],
    )
    .outcome;
    let EvalOutcome::Ready(value) = outcome else {
        panic!("{outcome:?}")
    };
    let SemConstValue::ItemCode { code, .. } = value.value(db) else {
        panic!("{value:?}")
    };
    assert!(
        input_mod.all_impl_traits(db)[0]
            .methods(db)
            .next()
            .is_none()
    );
    let header_range = derive_header_range(db, input_mod);
    let frozen_body = code.freeze(db, Some(impl_scope)).unwrap().0;
    drop(outcome);
    let url = file.url(db).unwrap();
    let plan = FrozenGenerationRequest::complete(
        url.clone(),
        RequestSite::Header(header_range),
        FrozenCode::Empty {
            kind: FrozenCodeKind::Item,
        },
        frozen_body,
    );
    db.generation_inputs().replace_files(db, &[url], &[plan]);
}

#[test]
fn single_db_staging_checks_original_ast_and_retains_private_producer_hygiene() {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("quote-output.fe".into(), SOURCE);
    prepare_single_db(&mut db, file);
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    let impl_trait = module.all_impl_traits(&db)[0];
    let function = impl_trait
        .methods(&db)
        .find(|f| {
            f.name(&db)
                .to_opt()
                .is_some_and(|n| n.data(&db) == "generated_count")
        })
        .expect("generated trait method");
    assert_eq!(
        function.scope().parent(&db),
        Some(impl_trait.scope()),
        "generated method retains derive header parent"
    );
    assert_eq!(
        function.body(&db).unwrap().containing_func(&db),
        Some(function),
        "generated body must retain its containing function"
    );
    let owner = BodyOwner::Func(function, None);
    let result =
        eval_body_owner_const(&db, owner, GenericSubst::for_body_owner(&db, owner, vec![])).outcome;
    let EvalOutcome::Ready(value) = result else {
        panic!("{result:?}")
    };
    assert!(
        matches!(value.value(&db), SemConstValue::Scalar { value: SemConstScalar::Int { value }, .. } if value.to_string() == "42")
    );
}

#[test]
fn generated_signature_and_body_share_producer_type_identity() {
    let source = SOURCE
        .replace(
            "trait Out { const fn generated_count() -> u256 }",
            "trait Out { const fn generated_count() -> author::Stamp }",
        )
        .replace(
            "mod author {",
            "mod author { pub struct Stamp { pub value: usize }",
        )
        .replace(
            "quote { const fn generated_count() -> u256 { boost(${n}) } }",
            "quote { const fn generated_count() -> Stamp { Stamp { value: ${n} } } }",
        )
        .replace("struct Pair", "struct Stamp { value: bool }\nstruct Pair");

    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("quote-output.fe".into(), &source);
    prepare_single_db(&mut db, file);
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    let impl_trait = module.all_impl_traits(&db)[0];
    let function = impl_trait
        .methods(&db)
        .find(|f| {
            f.name(&db)
                .to_opt()
                .is_some_and(|n| n.data(&db) == "generated_count")
        })
        .expect("generated trait method");
    let producer_ty = resolve_lib_type_path(&db, module.scope(), "author::Stamp").unwrap();
    let target_ty = resolve_lib_type_path(&db, module.scope(), "Stamp").unwrap();
    assert_ne!(producer_ty, target_ty);
    assert_eq!(function.return_ty(&db), producer_ty);

    let owner = BodyOwner::Func(function, None);
    let result =
        eval_body_owner_const(&db, owner, GenericSubst::for_body_owner(&db, owner, vec![])).outcome;
    let EvalOutcome::Ready(value) = result else {
        panic!("{result:?}")
    };
    let SemConstValue::Struct { ty, fields } = value.value(&db) else {
        panic!("{value:?}")
    };
    assert_eq!(*ty, producer_ty);
    assert_eq!(fields.len(), 1);
    assert!(
        matches!(fields[0].value(&db), SemConstValue::Scalar { value: SemConstScalar::Int { value }, .. } if value.to_string() == "2")
    );
}

#[test]
fn generated_negative_signed_scalar_keeps_minimum_value() {
    let source = SOURCE
        .replace(
            "trait Out { const fn generated_count() -> u256 }",
            "trait Out { const fn generated_count() -> i8 }",
        )
        .replace(
            "let n = field_count(target)",
            "let _ = field_count(target)\n let n: i8 = -128",
        )
        .replace(
            "const fn generated_count() -> u256 { boost(${n}) }",
            "const fn generated_count() -> i8 { ${n} }",
        );

    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("quote-output.fe".into(), &source);
    prepare_single_db(&mut db, file);
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    let impl_trait = module.all_impl_traits(&db)[0];
    let function = impl_trait
        .methods(&db)
        .find(|f| {
            f.name(&db)
                .to_opt()
                .is_some_and(|n| n.data(&db) == "generated_count")
        })
        .expect("generated trait method");
    let owner = BodyOwner::Func(function, None);
    let result =
        eval_body_owner_const(&db, owner, GenericSubst::for_body_owner(&db, owner, vec![])).outcome;
    let EvalOutcome::Ready(value) = result else {
        panic!("{result:?}")
    };
    assert!(
        matches!(value.value(&db), SemConstValue::Scalar { value: SemConstScalar::Int { value }, .. } if value.to_string() == "-128")
    );
}

#[test]
fn frozen_item_request_publishes_const_and_interface_type() {
    let source = r#"use core::meta::{Code, Item}
trait Out {
    type Output
    const GENERATED: Self::Output
}
struct Target {}
struct Make {}
const fn make_interface() -> Code<Item> {
    quote {
        type Output = u256
    }
}
const fn make_body() -> Code<Item> {
    quote {
        const GENERATED: u256 = 7
    }
}
impl Out for Target with (Make)
const CHECK: u256 = <Target as Out>::GENERATED
"#;
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("generated-const.fe".into(), source);
    let input_mod = db.top_mod_in(file, Stage::InterfaceInput);
    let impl_scope = input_mod.all_impl_traits(&db)[0].scope();
    let header_range = derive_header_range(&db, input_mod);

    let iface_owner = BodyOwner::Func(find_func(&db, input_mod, "make_interface"), None);
    let EvalOutcome::Ready(iface_val) = eval_body_owner_const(
        &db,
        iface_owner,
        GenericSubst::for_body_owner(&db, iface_owner, vec![]),
    )
    .outcome
    else {
        panic!("interface quote evaluation failed");
    };
    let SemConstValue::ItemCode {
        code: iface_code, ..
    } = iface_val.value(&db)
    else {
        panic!("provider did not return interface item code");
    };
    let frozen_iface = iface_code.freeze(&db, Some(impl_scope)).unwrap().0;

    let url = file.url(&db).unwrap();
    // Stage 1: publish interface only and verify ClosedInterface sees Output = u256.
    db.generation_inputs().replace_files(
        &mut db,
        std::slice::from_ref(&url),
        &[FrozenGenerationRequest::with_interface(
            url.clone(),
            RequestSite::Header(header_range),
            frozen_iface.clone(),
        )],
    );
    let closed_mod = db.top_mod_in(file, Stage::ClosedInterface);
    assert_eq!(
        closed_mod.all_impl_traits(&db)[0].assoc_types(&db).count(),
        1
    );
    assert!(
        closed_mod.all_impl_traits(&db)[0]
            .hir_consts(&db)
            .is_empty()
    );

    // Stage 2: evaluate body against ClosedInterface and publish complete plan.
    let body_owner = BodyOwner::Func(find_func(&db, closed_mod, "make_body"), None);
    let EvalOutcome::Ready(body_val) = eval_body_owner_const(
        &db,
        body_owner,
        GenericSubst::for_body_owner(&db, body_owner, vec![]),
    )
    .outcome
    else {
        panic!("body quote evaluation failed");
    };
    let SemConstValue::ItemCode {
        code: body_code, ..
    } = body_val.value(&db)
    else {
        panic!("provider did not return body item code");
    };
    let closed_impl_scope = closed_mod.all_impl_traits(&db)[0].scope();
    let frozen_body = body_code.freeze(&db, Some(closed_impl_scope)).unwrap().0;
    db.generation_inputs().replace_files(
        &mut db,
        std::slice::from_ref(&url),
        &[FrozenGenerationRequest::complete(
            url.clone(),
            RequestSite::Header(header_range),
            frozen_iface,
            frozen_body,
        )],
    );

    let (prepared_mod, _) = db.top_mod(file);
    db.assert_no_diags(prepared_mod);

    let check_const = prepared_mod
        .children_non_nested(&db)
        .find_map(|item| match item {
            ItemKind::Const(c)
                if c.name(&db)
                    .to_opt()
                    .is_some_and(|name| name.data(&db) == "CHECK") =>
            {
                Some(c)
            }
            _ => None,
        })
        .expect("CHECK const");
    let result = eval_body_owner_const(
        &db,
        BodyOwner::Const(check_const),
        GenericSubst::for_body_owner(&db, BodyOwner::Const(check_const), vec![]),
    )
    .outcome;
    let EvalOutcome::Ready(value) = result else {
        panic!("generated const did not evaluate: {result:?}");
    };
    assert!(
        matches!(value.value(&db), SemConstValue::Scalar { value: SemConstScalar::Int { value }, .. } if value.to_string() == "7")
    );
}

#[test]
fn trait_header_enforces_stage_member_conformance_and_rejects_impl_blocks() {
    let bad_source = r#"use core::meta::{Code, Item}
trait Out {
    type Output
    const COUNT: u256
    const fn sum(self) -> u256
}
struct Inspect {}
struct Pair { first: u256, second: u256 }
const fn make_impl() -> Code<Item> {
    quote {
        impl Pair {
            pub const fn zero() -> u256 { 0 }
        }
    }
}
const fn make_fn_in_interface() -> Code<Item> {
    quote {
        const fn sum(self) -> u256 { 0 }
    }
}
const fn make_type_in_body() -> Code<Item> {
    quote {
        type Output = u256
    }
}
impl Out for Pair with (Inspect)
"#;
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("trait-header-bad.fe".into(), bad_source);
    let input_mod = db.top_mod_in(file, Stage::InterfaceInput);
    let impl_scope = input_mod.all_impl_traits(&db)[0].scope();
    let header_range = derive_header_range(&db, input_mod);
    let url = file.url(&db).unwrap();

    let eval_code = |db: &HirAnalysisTestDb, name: &str| {
        let owner = BodyOwner::Func(find_func(db, input_mod, name), None);
        let EvalOutcome::Ready(val) =
            eval_body_owner_const(db, owner, GenericSubst::for_body_owner(db, owner, vec![]))
                .outcome
        else {
            panic!("quote evaluation failed for {name}");
        };
        let SemConstValue::ItemCode { code, .. } = val.value(db) else {
            panic!("provider did not return item code");
        };
        code.freeze(db, Some(impl_scope)).unwrap().0
    };

    let impl_code = eval_code(&db, "make_impl");
    let fn_code = eval_code(&db, "make_fn_in_interface");
    let type_code = eval_code(&db, "make_type_in_body");

    // 1. `impl` block rejected inside generated body.
    db.generation_inputs().replace_files(
        &mut db,
        std::slice::from_ref(&url),
        &[FrozenGenerationRequest::complete(
            url.clone(),
            RequestSite::Header(header_range),
            FrozenCode::Empty {
                kind: FrozenCodeKind::Item,
            },
            impl_code,
        )],
    );
    let prepared = db.top_mod(file).0;
    let errors = fe_hir::lower::generation_lowering_errors(&db, prepared);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].file, file);
    assert!(
        errors[0]
            .message
            .contains("`impl` declarations are not allowed inside generated code"),
        "{}",
        errors[0].message
    );

    // 2. Function rejected inside Stage-1 interface output.
    db.generation_inputs().replace_files(
        &mut db,
        std::slice::from_ref(&url),
        &[FrozenGenerationRequest::with_interface(
            url.clone(),
            RequestSite::Header(header_range),
            fn_code,
        )],
    );
    let closed = db.top_mod_in(file, Stage::ClosedInterface);
    let errors = fe_hir::lower::generation_lowering_errors(&db, closed);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0]
            .message
            .contains("a derive interface quotation may only produce associated types or shapes"),
        "{}",
        errors[0].message
    );

    // 3. Associated type rejected inside Stage-2 body output.
    db.generation_inputs().replace_files(
        &mut db,
        std::slice::from_ref(&url),
        &[FrozenGenerationRequest::complete(
            url.clone(),
            RequestSite::Header(header_range),
            FrozenCode::Empty {
                kind: FrozenCodeKind::Item,
            },
            type_code,
        )],
    );
    let prepared = db.top_mod(file).0;
    let errors = fe_hir::lower::generation_lowering_errors(&db, prepared);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0]
            .message
            .contains("a derive body quotation may only produce functions or constants"),
        "{}",
        errors[0].message
    );
}
