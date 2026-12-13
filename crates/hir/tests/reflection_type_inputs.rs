use fe_hir::analysis::semantic::{
    CtfeError, EvalFailure, EvalOutcome, GenericSubst, SemConstId, SemConstScalar, SemConstValue,
    SemanticInstance, eval_body_owner_const, eval_body_owner_const_with_args,
    identity_semantic_instance_key,
    normalized::{SemanticBodyAdmission, runtime_semantic_body_admission},
};
use fe_hir::analysis::ty::corelib::resolve_lib_type_path;
use fe_hir::analysis::ty::ty_check::{BodyOwner, check_func_body};
use fe_hir::core::meta::{MetaValue, ReflectionError, TypeHandle, type_handle_argument};
use fe_hir::test_db::{HirAnalysisTestDb, find_func};
use num_bigint::BigInt;

fn eval_u256(db: &HirAnalysisTestDb, func: fe_hir::hir_def::Func<'_>) -> u64 {
    let owner = BodyOwner::Func(func, None);
    let outcome = eval_body_owner_const(
        db,
        owner,
        GenericSubst::for_body_owner(db, owner, Vec::new()),
    )
    .outcome;
    let EvalOutcome::Ready(value) = outcome else {
        panic!("expected ready constant evaluation, got {outcome:?}");
    };
    match value.value(db) {
        SemConstValue::Scalar {
            value: SemConstScalar::Int { value },
            ..
        } => value.try_into().expect("u64 result"),
        other => panic!("expected integer scalar, got {other:?}"),
    }
}

#[test]
fn reflects_structs_enums_and_tuples_through_unified_type_handle() {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(
        "reflect_shapes.fe".into(),
        r#"
use core::meta::{
    Type, Field, Variant, type_of, is_struct, is_enum, is_tuple,
    field_count, field, field_index, field_type,
    variant_count, variant, variant_index,
    is_unit_variant, is_tuple_variant, is_record_variant,
    variant_field_count, variant_field,
}

struct Inner {
    a: u256,
    b: bool,
}

struct Outer {
    inner: Inner,
    tag: u8,
}

enum Choice {
    Empty,
    Single(u256),
    Named { x: u256, y: Inner },
}

const fn check_struct() -> u256 {
    let outer: Type = type_of<Outer>()
    assert(is_struct(outer))
    assert(!is_enum(outer))
    assert(!is_tuple(outer))
    assert(field_count(outer) == 2)
    let f0: Field = field(outer, 0)
    let f1: Field = field(outer, 1)
    assert(field_index(f0) == 0)
    assert(field_index(f1) == 1)
    let inner_ty: Type = field_type(f0)
    assert(is_struct(inner_ty))
    assert(field_count(inner_ty) == 2)
    let tag_ty: Type = field_type(f1)
    assert(!is_struct(tag_ty))
    assert(!is_enum(tag_ty))
    assert(!is_tuple(tag_ty))
    42
}

const fn check_enum() -> u256 {
    let ch: Type = type_of<Choice>()
    assert(is_enum(ch))
    assert(!is_struct(ch))
    assert(!is_tuple(ch))
    assert(variant_count(ch) == 3)

    let v0: Variant = variant(ch, 0)
    assert(variant_index(v0) == 0)
    assert(is_unit_variant(v0))
    assert(!is_tuple_variant(v0))
    assert(!is_record_variant(v0))
    assert(variant_field_count(v0) == 0)

    let v1: Variant = variant(ch, 1)
    assert(variant_index(v1) == 1)
    assert(!is_unit_variant(v1))
    assert(is_tuple_variant(v1))
    assert(!is_record_variant(v1))
    assert(variant_field_count(v1) == 1)
    assert(field_index(variant_field(v1, 0)) == 0)

    let v2: Variant = variant(ch, 2)
    assert(variant_index(v2) == 2)
    assert(!is_unit_variant(v2))
    assert(!is_tuple_variant(v2))
    assert(is_record_variant(v2))
    assert(variant_field_count(v2) == 2)
    let vf1: Field = variant_field(v2, 1)
    assert(field_index(vf1) == 1)
    assert(is_struct(field_type(vf1)))
    assert(field_count(field_type(vf1)) == 2)
    77
}

const fn check_tuples() -> u256 {
    let empty: Type = type_of<()>()
    assert(is_tuple(empty))
    assert(!is_struct(empty))
    assert(field_count(empty) == 0)

    let single: Type = type_of<(Inner,)>()
    assert(is_tuple(single))
    assert(field_count(single) == 1)
    assert(is_struct(field_type(field(single, 0))))

    let pair: Type = type_of<(u256, Choice)>()
    assert(is_tuple(pair))
    assert(field_count(pair) == 2)
    assert(is_enum(field_type(field(pair, 1))))
    99
}
"#,
    );
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    assert_eq!(eval_u256(&db, find_func(&db, module, "check_struct")), 42);
    assert_eq!(eval_u256(&db, find_func(&db, module, "check_enum")), 77);
    assert_eq!(eval_u256(&db, find_func(&db, module, "check_tuples")), 99);
}

#[test]
fn reflects_generic_and_const_generic_applied_and_authored_forms() {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(
        "reflect_generics.fe".into(),
        r#"
use core::meta::{Type, type_of, is_struct, field_count, field, field_type}

struct Pair<T, const N: usize> {
    head: T,
    items: [T; N],
}

const fn applied_fields() -> u256 {
    let t: Type = type_of<Pair<u256, 3>>()
    assert(is_struct(t))
    assert(field_count(t) == 2)
    let _ = field_type(field(t, 0))
    let _ = field_type(field(t, 1))
    2
}

const fn inspect_passed_subject(_ subject: Type) -> usize {
    assert(is_struct(subject))
    let _ = field_type(field(subject, 0))
    field_count(subject)
}

const fn open_abstract_field(_ subject: Type) -> bool {
    is_struct(field_type(field(subject, 0)))
}
"#,
    );
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);
    assert_eq!(eval_u256(&db, find_func(&db, module, "applied_fields")), 2);

    // Issue a TypeHandle for generic `Pair<T, N>` with its authored params.
    let pair_struct = module.all_structs(&db)[0];
    let adt = fe_hir::analysis::ty::adt_def::AdtRef::from(pair_struct).as_adt(&db);
    let adt_ty = fe_hir::analysis::ty::ty_def::TyId::new(
        &db,
        fe_hir::analysis::ty::ty_def::TyData::TyBase(fe_hir::analysis::ty::ty_def::TyBase::Adt(
            adt,
        )),
    );
    let schema = fe_hir::analysis::ty::ty_lower::ParamSchemaId::full(&db, pair_struct.into());
    let params: Vec<_> = fe_hir::analysis::ty::ty_lower::ParamDomainId::full(&db, schema)
        .slots(&db)
        .map(|slot| schema.formal_at(&db, slot).unwrap())
        .collect();
    let generic_subject_ty = fe_hir::analysis::ty::ty_def::TyId::foldl(&db, adt_ty, &params);
    let handle = TypeHandle::for_subject(&db, generic_subject_ty, pair_struct.scope())
        .expect("generic struct over its own authored params is reflectable");
    let arg = type_handle_argument(&db, handle).expect("core::meta::Type available");

    let inspect_fn = find_func(&db, module, "inspect_passed_subject");
    let inspect_owner = BodyOwner::Func(inspect_fn, None);
    let outcome = eval_body_owner_const_with_args(
        &db,
        inspect_owner,
        GenericSubst::for_body_owner(&db, inspect_owner, Vec::new()),
        vec![arg],
    )
    .outcome;
    match outcome {
        EvalOutcome::Ready(val) => match val.value(&db) {
            SemConstValue::Scalar {
                value: SemConstScalar::Int { value },
                ..
            } => assert_eq!(*value, BigInt::from(2)),
            other => panic!("expected usize 2, got {other:?}"),
        },
        other => panic!("expected ready reflection over authored generic params, got {other:?}"),
    }

    // Opening a structural view on the abstract type parameter `T` must fail cleanly.
    let open_fn = find_func(&db, module, "open_abstract_field");
    let open_owner = BodyOwner::Func(open_fn, None);
    let failed = eval_body_owner_const_with_args(
        &db,
        open_owner,
        GenericSubst::for_body_owner(&db, open_owner, Vec::new()),
        vec![arg],
    )
    .outcome;
    assert!(
        matches!(
            failed,
            EvalOutcome::Failed(EvalFailure::Ctfe(CtfeError::InvalidOperation { ref message, .. }))
                if message.contains("abstract type parameter")
        ),
        "expected abstract type parameter rejection, got {failed:?}"
    );
}

#[test]
fn carrying_type_identity_does_not_open_structure_for_generics_projections_or_private_defs() {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(
        "reflect_carry_vs_open.fe".into(),
        r#"
use core::meta::{Type, type_of, is_struct, field_count, field, field_type}

trait HasOut {
    type Out
}

struct Wrap<T: HasOut> {
    raw: T,
    proj: T::Out,
}

mod hidden {
    pub struct Opaque {
        secret: u256,
    }
}

const fn carry_type_of_generic<A>() -> Type {
    type_of<A>()
}

const fn carry_opaque_without_opening() -> Type {
    type_of<hidden::Opaque>()
}

const fn carry_wrap_fields(_ subject: Type) -> (Type, Type) {
    let raw_ty: Type = field_type(field(subject, 0))
    let proj_ty: Type = field_type(field(subject, 1))
    (raw_ty, proj_ty)
}

const fn open_projection_field(_ subject: Type) -> bool {
    is_struct(field_type(field(subject, 1)))
}
"#,
    );
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    // Carrying `type_of<hidden::Opaque>()` succeeds without opening its private field.
    let carry_opaque = find_func(&db, module, "carry_opaque_without_opening");
    let carry_opaque_owner = BodyOwner::Func(carry_opaque, None);
    let opaque_out = eval_body_owner_const(
        &db,
        carry_opaque_owner,
        GenericSubst::for_body_owner(&db, carry_opaque_owner, Vec::new()),
    )
    .outcome;
    assert!(
        matches!(opaque_out, EvalOutcome::Ready(_)),
        "carrying opaque Type without opening view must succeed, got {opaque_out:?}"
    );

    // Carrying `Type` for `Wrap<T>` and reading `field_type` of `T` and `T::Out` succeeds!
    let wrap_struct = module.all_structs(&db)[0];
    let adt = fe_hir::analysis::ty::adt_def::AdtRef::from(wrap_struct).as_adt(&db);
    let adt_ty = fe_hir::analysis::ty::ty_def::TyId::new(
        &db,
        fe_hir::analysis::ty::ty_def::TyData::TyBase(fe_hir::analysis::ty::ty_def::TyBase::Adt(
            adt,
        )),
    );
    let schema = fe_hir::analysis::ty::ty_lower::ParamSchemaId::full(&db, wrap_struct.into());
    let params: Vec<_> = fe_hir::analysis::ty::ty_lower::ParamDomainId::full(&db, schema)
        .slots(&db)
        .map(|slot| schema.formal_at(&db, slot).unwrap())
        .collect();
    let generic_wrap_ty = fe_hir::analysis::ty::ty_def::TyId::foldl(&db, adt_ty, &params);
    let handle = TypeHandle::for_subject(&db, generic_wrap_ty, wrap_struct.scope())
        .expect("Wrap<T> subject handle");
    let arg = type_handle_argument(&db, handle).expect("core::meta::Type available");

    let carry_fields = find_func(&db, module, "carry_wrap_fields");
    let carry_fields_owner = BodyOwner::Func(carry_fields, None);
    let carried = eval_body_owner_const_with_args(
        &db,
        carry_fields_owner,
        GenericSubst::for_body_owner(&db, carry_fields_owner, Vec::new()),
        vec![arg],
    )
    .outcome;
    assert!(
        matches!(carried, EvalOutcome::Ready(_)),
        "carrying field_type of generic T and symbolic T::Out must succeed, got {carried:?}"
    );

    // Opening a structural view on symbolic projection `T::Out` rejects cleanly.
    let open_proj = find_func(&db, module, "open_projection_field");
    let open_proj_owner = BodyOwner::Func(open_proj, None);
    let proj_fail = eval_body_owner_const_with_args(
        &db,
        open_proj_owner,
        GenericSubst::for_body_owner(&db, open_proj_owner, Vec::new()),
        vec![arg],
    )
    .outcome;
    assert!(
        matches!(
            proj_fail,
            EvalOutcome::Failed(EvalFailure::Ctfe(CtfeError::InvalidOperation { .. }))
        ),
        "opening structural view on symbolic projection T::Out must reject, got {proj_fail:?}"
    );

    // Carrying `type_of<A>()` over an abstract type parameter A succeeds!
    let carry_generic = find_func(&db, module, "carry_type_of_generic");
    let generic_a = params[0];
    let carry_owner = BodyOwner::Func(carry_generic, None);
    let carried_a = eval_body_owner_const(
        &db,
        carry_owner,
        GenericSubst::for_body_owner(&db, carry_owner, vec![generic_a]),
    )
    .outcome;
    assert!(
        matches!(carried_a, EvalOutcome::Ready(_)),
        "carrying type_of<A>() over abstract generic param A must succeed, got {carried_a:?}"
    );
}

#[test]
fn reflection_enforces_single_visibility_authority_across_modules() {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(
        "reflect_vis.fe".into(),
        r#"
mod hidden {
    use core::meta::{type_of, field_count}

    pub struct Sealed {
        secret: u256,
    }

    pub struct Open {
        pub visible: u256,
    }

    pub const fn inside_sealed_fields() -> usize {
        field_count(type_of<Sealed>())
    }
}

use core::meta::{type_of, field_count}

const fn outside_open_fields() -> usize {
    field_count(type_of<hidden::Open>())
}

const fn outside_sealed_fields() -> usize {
    field_count(type_of<hidden::Sealed>())
}
"#,
    );
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    let inside = module
        .all_funcs(&db)
        .iter()
        .copied()
        .find(|func| {
            func.name(&db)
                .to_opt()
                .is_some_and(|ident| ident.data(&db) == "inside_sealed_fields")
        })
        .expect("inside_sealed_fields in hidden module");
    assert_eq!(eval_u256(&db, inside), 1);
    assert_eq!(
        eval_u256(&db, find_func(&db, module, "outside_open_fields")),
        1
    );

    let outside_sealed = find_func(&db, module, "outside_sealed_fields");
    let outside_owner = BodyOwner::Func(outside_sealed, None);
    let outcome = eval_body_owner_const(
        &db,
        outside_owner,
        GenericSubst::for_body_owner(&db, outside_owner, Vec::new()),
    )
    .outcome;
    assert!(
        matches!(
            outcome,
            EvalOutcome::Failed(EvalFailure::Ctfe(CtfeError::InvalidOperation { ref message, .. }))
                if message == ReflectionError::InvisibleField.message()
        ),
        "expected invisible field rejection, got {outcome:?}"
    );
}

#[test]
fn forged_carrier_and_runtime_escape_are_rejected() {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(
        "reflect_phase.fe".into(),
        r#"
use core::meta::{Type, Code, Expr, type_of, field_count}

struct S { x: u256 }

fn takes_type(_ t: Type) {}
fn returns_code() -> Code<Expr> { todo() }

const fn sneaky_reflect() -> u256 {
    let _ = field_count(type_of<S>())
    1
}

fn calls_sneaky_at_runtime() -> u256 {
    sneaky_reflect()
}

const fn ok_in_const() -> u256 {
    sneaky_reflect()
}
"#,
    );
    let (module, _) = db.top_mod(file);

    for bad in ["takes_type", "returns_code", "calls_sneaky_at_runtime"] {
        let func = find_func(&db, module, bad);
        let (diags, _) = check_func_body(&db, func);
        assert!(
            !diags.is_empty(),
            "expected compile-time phase diagnostic on `{bad}`"
        );
    }

    // Direct runtime admission of a compile-time-only const fn must also reject.
    let sneaky = find_func(&db, module, "sneaky_reflect");
    let instance = SemanticInstance::new(
        &db,
        identity_semantic_instance_key(&db, BodyOwner::Func(sneaky, None)),
    );
    assert!(
        matches!(
            runtime_semantic_body_admission(&db, instance),
            SemanticBodyAdmission::Rejected(_)
        ),
        "expected runtime admission rejection for compile-time-only const fn"
    );

    // Calling the same `const fn` at compile time succeeds.
    assert_eq!(eval_u256(&db, find_func(&db, module, "ok_in_const")), 1);

    // A forged struct value pretending to be `core::meta::Type` fails verification.
    let type_carrier =
        resolve_lib_type_path(&db, module.scope(), "core::meta::Type").expect("core::meta::Type");
    let forged = SemConstId::new(
        &db,
        SemConstValue::Struct {
            ty: type_carrier,
            fields: Box::new([fe_hir::analysis::semantic::bool_const(&db, false)]),
        },
    );
    assert!(!fe_hir::core::meta::issued_metadata_leaves(&db, forged));
    let _ = MetaValue::Type;
}
