use std::fs;

use common::{InputDb, compilation::Target, diagnostics::CompleteDiagnostic};
use fe_driver::{
    DriverDataBase,
    artifact::{Artifact, produce_const_artifact},
};
use hir::{
    analysis::diagnostics::DiagnosticVoucher, core::generation::ingot_generation_diagnostics,
    hir_def::HirIngot,
};
use salsa::Setter;
use tempfile::tempdir;
use url::Url;

type DepSpec<'a> = (&'a str, &'a str);
type IngotSpec<'a> = (&'a str, &'a str, &'a [DepSpec<'a>]);

fn setup_multi_ingot(
    dir: &std::path::Path,
    target: Target,
    ingots: &[IngotSpec<'_>],
    entry: &str,
) -> (DriverDataBase, Url) {
    for &(name, src, deps) in ingots {
        let pkg_dir = dir.join(name);
        fs::create_dir_all(pkg_dir.join("src")).unwrap();
        let mut toml = format!("[ingot]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
        if !deps.is_empty() {
            toml.push_str("[dependencies]\n");
            for &(dep_name, dep_path) in deps {
                toml.push_str(&format!("{dep_name} = {{ path = \"{dep_path}\" }}\n"));
            }
        }
        fs::write(pkg_dir.join("fe.toml"), toml).unwrap();
        fs::write(pkg_dir.join("src/lib.fe"), src).unwrap();
    }

    let mut db = DriverDataBase::default();
    db.compilation_settings().set_target(&mut db).to(target);
    let entry_url = Url::from_directory_path(dir.join(entry)).unwrap();
    assert!(
        !fe_driver::init_ingot(&mut db, &entry_url),
        "init_ingot failed for {entry_url}"
    );
    (db, entry_url)
}

fn check_ingot_diags(db: &DriverDataBase, ingot_url: &Url) -> (Vec<CompleteDiagnostic>, String) {
    let ingot = db
        .workspace()
        .containing_ingot(db, ingot_url.clone())
        .expect("ingot");
    let mut diags: Vec<CompleteDiagnostic> = ingot_generation_diagnostics(db, ingot)
        .iter()
        .map(|d| d.to_complete(db))
        .collect();
    let root_mod = ingot.root_mod(db);
    let hir_diags = db.run_on_top_mod(root_mod);
    diags.extend(hir_diags.finalize(db));
    drop(hir_diags);
    let text = db.format_complete_diagnostics(&diags);
    (diags, text)
}

fn produce_ingot_const(
    db: &DriverDataBase,
    ingot_url: &Url,
    name: &str,
) -> Result<Artifact, String> {
    let ingot = db
        .workspace()
        .containing_ingot(db, ingot_url.clone())
        .expect("ingot");
    let root_mod = ingot.root_mod(db);
    produce_const_artifact(db, root_mod, name).map_err(|e| e.format(db))
}

#[test]
fn function_item_identity_instantiation_labels_modes_and_body_denial() {
    let tmp = tempdir().unwrap();
    let subject_src = r#"
pub mod left {
    pub fn helper() -> u32 {
        todo()
    }
}

pub mod right {
    pub fn helper() -> bool {
        todo()
    }
}

pub fn labeled_sig(_ first: u32, second: bool, third: mut u64, fourth: own u8) -> u32 {
    todo()
}

pub fn id<T>(_ x: T) -> T {
    todo()
}

pub struct Counter {
    pub value: u32,
}

impl Counter {
    pub fn get(self) -> u32 {
        todo()
    }
    pub fn bump(mut self, delta: u32) -> u32 {
        todo()
    }
    pub fn consume(own self) -> u32 {
        todo()
    }
}
"#;

    let consumer_src = r#"
use core::meta::{Ident, ident_eq, ident_of}
use core::reflect::{
    DeclKind, GenericParamKind, ParamMode, Reflect, decl_as_func, decl_eq,
    decl_kind, decl_name, func_decl, func_eq, func_generic_arg_count,
    func_generic_arg_kind, func_generic_param_count, func_generic_param_kind,
    func_generic_param_name, func_generic_type_arg, func_has_body,
    func_has_receiver, func_is_instantiated, func_param_count,
    func_param_has_label, func_param_has_name, func_param_is_label_suppressed,
    func_param_is_receiver, func_param_label, func_param_mode, func_param_name,
    func_param_site, func_param_ty, func_receiver_ty, func_return_ty, func_site,
    function_of, type_eq,
}
use subject::{Counter, id, labeled_sig, left, right}

pub const CHECK: (usize, [u8; 4]) uses (Reflect) = {
    let l = function_of(left::helper)
    let r = function_of(right::helper)
    let dl = func_decl(l)
    let dr = func_decl(r)
    assert(!decl_eq(dl, dr))
    assert(decl_kind(dl) == DeclKind::Func)
    assert(ident_eq(decl_name(dl), decl_name(dr)))
    assert(!func_eq(l, r))
    assert(func_is_instantiated(l))
    assert(func_has_body(l))

    let l_decl_fn = decl_as_func(dl)
    assert(!func_is_instantiated(l_decl_fn))
    assert(!func_eq(l, l_decl_fn))
    assert(decl_eq(func_decl(l_decl_fn), dl))

    // Generic instantiations remain distinct.
    let id_u32 = function_of(id<u32>)
    let id_bool = function_of(id<bool>)
    assert(!func_eq(id_u32, id_bool))
    assert(decl_eq(func_decl(id_u32), func_decl(id_bool)))
    assert(func_generic_param_count(id_u32) == 1)
    assert(func_generic_param_kind(id_u32, 0) == GenericParamKind::Type)
    assert(ident_eq(func_generic_param_name(id_u32, 0), ident_of("T")))
    assert(func_generic_arg_count(id_u32) == 1)
    assert(func_generic_arg_kind(id_u32, 0) == GenericParamKind::Type)
    assert(type_eq(func_generic_type_arg(id_u32, 0), u32))
    assert(type_eq(func_generic_type_arg(id_bool, 0), bool))
    assert(type_eq(func_return_ty(id_u32), u32))
    assert(type_eq(func_return_ty(id_bool), bool))

    // Unlabeled vs labeled vs mut vs own parameters.
    let sig = function_of(labeled_sig)
    assert(!func_has_receiver(sig))
    assert(func_param_count(sig) == 4)
    assert(!func_param_has_label(sig, 0))
    assert(func_param_is_label_suppressed(sig, 0))
    assert(func_param_has_name(sig, 0))
    assert(ident_eq(func_param_name(sig, 0), ident_of("first")))
    assert(func_param_mode(sig, 0) == ParamMode::View)
    assert(type_eq(func_param_ty(sig, 0), u32))

    assert(func_param_has_label(sig, 1))
    assert(!func_param_is_label_suppressed(sig, 1))
    assert(ident_eq(func_param_label(sig, 1), ident_of("second")))
    assert(ident_eq(func_param_name(sig, 1), ident_of("second")))
    assert(func_param_mode(sig, 1) == ParamMode::View)
    assert(type_eq(func_param_ty(sig, 1), bool))

    assert(func_param_mode(sig, 2) == ParamMode::Mut)
    assert(type_eq(func_param_ty(sig, 2), u64))
    assert(func_param_mode(sig, 3) == ParamMode::Own)
    assert(type_eq(func_param_ty(sig, 3), u8))
    let _fs = func_site(sig)
    let _ps = func_param_site(sig, 1)

    // Method receivers.
    let m_get = function_of(Counter::get)
    let m_bump = function_of(Counter::bump)
    let m_consume = function_of(Counter::consume)
    assert(func_has_receiver(m_get))
    assert(type_eq(func_receiver_ty(m_get), Counter))
    assert(func_param_is_receiver(m_get, 0))
    assert(!func_param_has_label(m_get, 0))
    assert(func_param_mode(m_get, 0) == ParamMode::View)
    assert(func_param_mode(m_bump, 0) == ParamMode::Mut)
    assert(func_param_mode(m_bump, 1) == ParamMode::View)
    assert(func_param_has_label(m_bump, 1))
    assert(func_param_mode(m_consume, 0) == ParamMode::Own)

    (1, [b'O', 0, 0, 0])
}
"#;

    let (db, consumer_url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("subject", subject_src, &[]),
            ("consumer", consumer_src, &[("subject", "../subject")]),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db, &consumer_url);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    let art = produce_ingot_const(&db, &consumer_url, "CHECK").expect("produce CHECK");
    assert_eq!(art.bytes, b"O");

    // Verify body_of is denied under Reflect alone.
    let deny_tmp = tempdir().unwrap();
    let deny_src = r#"
use core::reflect::{Body, Reflect, body_of, function_of}
fn target() -> u32 { 1 }
pub const DENIED: Body uses (Reflect) = body_of(function_of(target))
"#;
    let (deny_db, deny_url) = setup_multi_ingot(
        deny_tmp.path(),
        Target::Evm,
        &[("deny_body", deny_src, &[])],
        "deny_body",
    );
    let (deny_diags, deny_text) = check_ingot_diags(&deny_db, &deny_url);
    assert!(
        !deny_diags.is_empty(),
        "expected body_of to be denied under Reflect alone"
    );
    assert!(
        deny_text.contains("Bodies"),
        "expected diagnostic mentioning Bodies capability:\n{deny_text}"
    );
}

#[test]
fn function_of_rejects_closures_constructors_and_erased_callbacks() {
    let cases = [
        (
            "closure",
            r#"
use core::reflect::{Reflect, function_of}
pub const BAD: (usize, [u8; 4]) uses (Reflect) = {
    let _f = function_of(|_ x: u32| x)
    (1, [b'X', 0, 0, 0])
}
"#,
            "resolved function item",
        ),
        (
            "tuple_ctor",
            r#"
use core::reflect::{Reflect, function_of}
pub struct Wrap(pub u32)
pub const BAD: (usize, [u8; 4]) uses (Reflect) = {
    let _f = function_of(Wrap)
    (1, [b'X', 0, 0, 0])
}
"#,
            "resolved function item",
        ),
        (
            "variant_ctor",
            r#"
use core::reflect::{Reflect, function_of}
pub enum Opt { Some(u32), None }
pub const BAD: (usize, [u8; 4]) uses (Reflect) = {
    let _f = function_of(Opt::Some)
    (1, [b'X', 0, 0, 0])
}
"#,
            "resolved function item",
        ),
        (
            "int_value",
            r#"
use core::reflect::{Reflect, function_of}
pub const BAD: (usize, [u8; 4]) uses (Reflect) = {
    let x: u32 = 42
    let _f = function_of(x)
    (1, [b'X', 0, 0, 0])
}
"#,
            "resolved function item",
        ),
        (
            "erased_callback",
            r#"
use core::reflect::{FuncItem, Reflect, function_of}
fn inspect<F>(_ f: F) -> FuncItem uses (Reflect) {
    function_of(f)
}
pub const BAD: (usize, [u8; 4]) uses (Reflect) = {
    let _f = inspect(|_ x: u32| x)
    (1, [b'X', 0, 0, 0])
}
"#,
            "resolved function item",
        ),
    ];

    for (name, src, expected_substr) in cases {
        let tmp = tempdir().unwrap();
        let (db, url) = setup_multi_ingot(tmp.path(), Target::Evm, &[(name, src, &[])], name);
        let msg = produce_ingot_const(&db, &url, "BAD")
            .expect_err(&format!("case `{name}` should be rejected"));
        assert!(
            !msg.contains("could not be resolved"),
            "case `{name}` must hit a real BAD root, got:\n{msg}"
        );
        assert!(
            msg.contains(expected_substr),
            "case `{name}` should report `{expected_substr}`, got:\n{msg}"
        );
    }
}

#[test]
fn declared_vs_effective_params_and_modes() {
    let tmp = tempdir().unwrap();
    let subject_src = r#"
pub trait ShapeRunner<shape A> {
    fn run(self, ..A) -> usize
}

pub struct TwoArgs {}
impl ShapeRunner<(own u32, mut bool)> for TwoArgs {
    fn run(self, _ a: own u32, _ b: mut bool) -> usize {
        todo()
    }
}

pub struct Cell {
    pub n: u64,
}
impl Cell {
    pub fn peek(mut? self) -> mut? u64 {
        todo()
    }
}
"#;

    let consumer_src = r#"
use core::reflect::{
    DeclKind, EffectiveParamsStatus, ParamMode, Reflect, decl_as_func, decl_of,
    func_effective_param_count, func_effective_param_declared_index,
    func_effective_param_has_label, func_effective_param_mode,
    func_effective_param_ty, func_effective_params_status, func_param_count,
    func_param_is_spread, func_param_mode, func_trait_selection, function_of,
    module_entry_count, module_entry_decl, module_entry_kind, module_entry_name,
    trait_method, trait_selection_method, type_eq, type_module,
}
use core::meta::{ident_eq, ident_of}
use subject::{Cell, ShapeRunner, TwoArgs}

pub const CHECK: (usize, [u8; 4]) uses (Reflect) = {
    let cell_peek = function_of(Cell::peek)
    assert(func_param_mode(cell_peek, 0) == ParamMode::MaybeMut)
    assert(func_effective_params_status(cell_peek) == EffectiveParamsStatus::Exact)
    assert(func_effective_param_count(cell_peek) == 1)
    assert(func_effective_param_declared_index(cell_peek, 0) == 0)

    // Find ShapeRunner decl through module view.
    let m = type_module(TwoArgs)
    var i: usize = 0
    var trait_decl = module_entry_decl(m, 0)
    while i < module_entry_count(m) {
        if ident_eq(module_entry_name(m, i), ident_of("ShapeRunner")) {
            trait_decl = module_entry_decl(m, i)
        }
        i = i + 1
    }
    let abstract_run = trait_method(trait_decl, 0)
    assert(func_param_count(abstract_run) == 2)
    assert(!func_param_is_spread(abstract_run, 0))
    assert(func_param_is_spread(abstract_run, 1))
    assert(func_effective_params_status(abstract_run) == EffectiveParamsStatus::AbstractSpread)

    // Concrete spread expansion on TwoArgs::run via checked trait selection.
    let sel = func_trait_selection(function_of(TwoArgs::run))
    let impl_run = trait_selection_method(sel, 0)
    assert(func_effective_params_status(impl_run) == EffectiveParamsStatus::Exact)
    assert(func_effective_param_count(impl_run) == 3)
    assert(func_effective_param_declared_index(impl_run, 0) == 0)
    assert(func_effective_param_declared_index(impl_run, 1) == 1)
    assert(func_effective_param_declared_index(impl_run, 2) == 2)
    assert(func_effective_param_mode(impl_run, 1) == ParamMode::Own)
    assert(func_effective_param_mode(impl_run, 2) == ParamMode::Mut)
    assert(type_eq(func_effective_param_ty(impl_run, 0), TwoArgs))
    assert(type_eq(func_effective_param_ty(impl_run, 1), u32))
    assert(type_eq(func_effective_param_ty(impl_run, 2), bool))

    (1, [b'P', 0, 0, 0])
}
"#;

    let (db, consumer_url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("subject", subject_src, &[]),
            ("consumer", consumer_src, &[("subject", "../subject")]),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db, &consumer_url);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    let art = produce_ingot_const(&db, &consumer_url, "CHECK").expect("produce CHECK");
    assert_eq!(art.bytes, b"P");
}

#[test]
fn effects_declared_vs_resolved_rows_empty_abstract_and_no_provider_exec() {
    let tmp = tempdir().unwrap();
    let subject_src = r#"
pub struct Ctx {
    pub x: u32,
}
pub struct Log {
    pub n: u32,
}

pub trait Store {
    uses E
    fn write(self) uses E
}

pub struct EmptyStore {}
impl Store for EmptyStore {
    uses E = ()
    fn write(self) uses E {
        todo()
    }
}

pub struct LoggingStore {}
impl Store for LoggingStore {
    uses E = (log: mut Log)
    fn write(self) uses E {
        todo()
    }
}

pub fn with_direct_effects() uses (ctx: Ctx, log: mut Log) {
    todo()
}

pub fn with_store_row<S: Store>(_ s: S) uses S::E {
    todo()
}

pub struct NestedStore<S: Store> {}
impl<S: Store> Store for NestedStore<S> {
    uses E = (S::E)
    fn write(self) uses E {
        todo()
    }
}

pub fn with_nested_row<S: Store>(_ s: NestedStore<S>) uses <NestedStore<S> as Store>::E {
    todo()
}
"#;

    let consumer_src = r#"
use core::meta::{ident_eq, ident_of}
use core::reflect::{
    EffectKeyKind, EffectMutability, EffectStatus, Reflect,
    decl_as_func, effect_decl_has_explicit_name, effect_decl_key_kind,
    effect_decl_key_ty, effect_decl_mutability, effect_decl_name,
    effect_decl_row_name, effect_decl_site, effect_req_declared_index,
    effect_req_is_from_row, effect_req_key_kind, effect_req_key_ty,
    effect_req_mutability, effect_req_name, effect_req_site,
    effect_req_status, func_decl, func_declared_effect,
    func_declared_effect_count, func_resolved_effect,
    func_resolved_effect_count, func_resolved_effects_status, function_of,
    type_eq,
}
use subject::{Ctx, EmptyStore, Log, LoggingStore, NestedStore, with_direct_effects, with_nested_row, with_store_row}

pub const CHECK: (usize, [u8; 4]) uses (Reflect) = {
    // Direct effects.
    let direct = function_of(with_direct_effects)
    assert(func_declared_effect_count(direct) == 2)
    let e0 = func_declared_effect(direct, 0)
    assert(effect_decl_has_explicit_name(e0))
    assert(ident_eq(effect_decl_name(e0), ident_of("ctx")))
    assert(effect_decl_key_kind(e0) == EffectKeyKind::Type)
    assert(type_eq(effect_decl_key_ty(e0), Ctx))
    assert(effect_decl_mutability(e0) == EffectMutability::Read)
    let _s0 = effect_decl_site(e0)

    let e1 = func_declared_effect(direct, 1)
    assert(effect_decl_mutability(e1) == EffectMutability::Mut)
    assert(type_eq(effect_decl_key_ty(e1), Log))

    assert(func_resolved_effects_status(direct) == EffectStatus::Resolved)
    assert(func_resolved_effect_count(direct) == 2)

    // Concrete empty row is Resolved with count 0.
    let empty_inst = function_of(with_store_row<EmptyStore>)
    assert(func_declared_effect_count(empty_inst) == 1)
    let erow = func_declared_effect(empty_inst, 0)
    assert(effect_decl_key_kind(erow) == EffectKeyKind::Row)
    assert(ident_eq(effect_decl_row_name(erow), ident_of("E")))
    assert(func_resolved_effects_status(empty_inst) == EffectStatus::Resolved)
    assert(func_resolved_effect_count(empty_inst) == 0)

    // Concrete non-empty row expands with row origin and declared index.
    let log_inst = function_of(with_store_row<LoggingStore>)
    assert(func_declared_effect_count(log_inst) == 1)
    assert(func_resolved_effects_status(log_inst) == EffectStatus::Resolved)
    assert(func_resolved_effect_count(log_inst) == 1)
    let req = func_resolved_effect(log_inst, 0)
    assert(effect_req_status(req) == EffectStatus::Resolved)
    assert(effect_req_is_from_row(req))
    assert(effect_req_declared_index(req) == 0)
    assert(ident_eq(effect_req_name(req), ident_of("log")))
    assert(effect_req_key_kind(req) == EffectKeyKind::Type)
    assert(type_eq(effect_req_key_ty(req), Log))
    assert(effect_req_mutability(req) == EffectMutability::Mut)
    let _rs = effect_req_site(req)

    // Uninstantiated generic keeps row Abstract (never empty Resolved).
    let abs_decl_fn = decl_as_func(func_decl(empty_inst))
    assert(func_resolved_effects_status(abs_decl_fn) == EffectStatus::Abstract)
    assert(func_resolved_effect_count(abs_decl_fn) == 1)
    assert(effect_req_status(func_resolved_effect(abs_decl_fn, 0)) == EffectStatus::Abstract)

    // Nested row: concrete expands to Log; uninstantiated stays Abstract.
    let nested_log = function_of(with_nested_row<LoggingStore>)
    assert(func_resolved_effects_status(nested_log) == EffectStatus::Resolved)
    assert(func_resolved_effect_count(nested_log) == 1)
    assert(effect_req_is_from_row(func_resolved_effect(nested_log, 0)))

    let nested_decl_fn = decl_as_func(func_decl(nested_log))
    assert(func_resolved_effects_status(nested_decl_fn) == EffectStatus::Abstract)
    assert(func_resolved_effect_count(nested_decl_fn) == 1)
    assert(effect_req_status(func_resolved_effect(nested_decl_fn, 0)) == EffectStatus::Abstract)

    (1, [b'E', 0, 0, 0])
}
"#;

    let (db, consumer_url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("subject", subject_src, &[]),
            ("consumer", consumer_src, &[("subject", "../subject")]),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db, &consumer_url);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    let art = produce_ingot_const(&db, &consumer_url, "CHECK").expect("produce CHECK");
    assert_eq!(art.bytes, b"E");
}

#[test]
fn traits_associated_items_defaults_without_exec_and_selections() {
    let tmp = tempdir().unwrap();
    let subject_src = r#"
pub trait Base {}

pub trait Inspectable: Base {
    uses Row
    type Wrap: * -> *
    type Item = u32
    const DEFAULT_VAL: usize = 99
    fn required(self) -> u32
    fn defaulted(self) -> u32 {
        todo()
    }
}

pub struct UsesDefaults {}
impl Base for UsesDefaults {}
impl Inspectable for UsesDefaults {
    uses Row = ()
    type Wrap = Option
    fn required(self) -> u32 {
        todo()
    }
}

pub struct OverridesAll {}
impl Base for OverridesAll {}
impl Inspectable for OverridesAll {
    uses Row = ()
    type Wrap = Option
    type Item = bool
    const DEFAULT_VAL: usize = 7
    fn required(self) -> u32 {
        todo()
    }
    fn defaulted(self) -> u32 {
        todo()
    }
}

pub struct NoImpl {}

pub fn constrained<T: Inspectable>(_ x: T) -> u32 {
    todo()
}

pub fn bounded<const N: usize>() -> u32 where N > 0 {
    1
}
"#;

    let consumer_src = r#"
use core::meta::{ident_eq, ident_of}
use core::reflect::{
    Decl, ImplMemberOrigin, KindTag, PredicateKind, Reflect, TraitSelectionStatus,
    decl_as_func, decl_constraint, decl_constraint_count, decl_eq, func_constraint,
    func_constraint_count, func_decl, func_has_trait_selection, func_trait_selection,
    function_of, kind_arity, kind_tag, module_entry_count, module_entry_decl,
    module_entry_name, predicate_kind, predicate_selection, predicate_site,
    predicate_trait, trait_assoc_const_count, trait_assoc_const_has_default,
    trait_assoc_const_name, trait_assoc_const_site, trait_assoc_const_ty,
    trait_assoc_type_count, trait_assoc_type_default, trait_assoc_type_has_default,
    trait_assoc_type_kind, trait_assoc_type_name, trait_assoc_type_site,
    trait_method, trait_method_count, trait_method_has_default, trait_row_count,
    trait_row_name, trait_selection_assoc_const_origin,
    trait_selection_assoc_type, trait_selection_assoc_type_origin,
    trait_selection_method, trait_selection_method_origin, trait_selection_self_ty,
    trait_selection_status, trait_selection_trait, trait_super, trait_super_count,
    type_eq, type_module,
}
use subject::{OverridesAll, UsesDefaults, bounded, constrained}

pub const CHECK: (usize, [u8; 4]) uses (Reflect) = {
    let m = type_module(UsesDefaults)
    var i: usize = 0
    var tr = module_entry_decl(m, 0)
    while i < module_entry_count(m) {
        if ident_eq(module_entry_name(m, i), ident_of("Inspectable")) {
            tr = module_entry_decl(m, i)
        }
        i = i + 1
    }

    assert(trait_super_count(tr) == 1)
    let _sup = trait_super(tr, 0)
    assert(trait_row_count(tr) == 1)
    assert(ident_eq(trait_row_name(tr, 0), ident_of("Row")))

    assert(trait_method_count(tr) == 2)
    assert(!trait_method_has_default(tr, 0))
    assert(trait_method_has_default(tr, 1))
    let m1 = trait_method(tr, 1)
    assert(func_has_trait_selection(m1))
    assert(trait_selection_status(func_trait_selection(m1)) == TraitSelectionStatus::Assumed)

    assert(trait_assoc_type_count(tr) == 2)
    assert(ident_eq(trait_assoc_type_name(tr, 0), ident_of("Wrap")))
    assert(kind_tag(trait_assoc_type_kind(tr, 0)) == KindTag::Arrow)
    assert(kind_arity(trait_assoc_type_kind(tr, 0)) == 1)
    assert(!trait_assoc_type_has_default(tr, 0))
    assert(trait_assoc_type_has_default(tr, 1))
    assert(type_eq(trait_assoc_type_default(tr, 1), u32))
    let _ts = trait_assoc_type_site(tr, 0)

    assert(trait_assoc_const_count(tr) == 1)
    assert(ident_eq(trait_assoc_const_name(tr, 0), ident_of("DEFAULT_VAL")))
    assert(type_eq(trait_assoc_const_ty(tr, 0), usize))
    assert(trait_assoc_const_has_default(tr, 0))
    let _cs = trait_assoc_const_site(tr, 0)

    // Selection inheriting defaults without executing DEFAULT_VAL or defaulted().
    let use_def_fn = function_of(UsesDefaults::defaulted)
    assert(func_has_trait_selection(use_def_fn))
    let s_def = func_trait_selection(use_def_fn)
    assert(trait_selection_status(s_def) == TraitSelectionStatus::Selected)
    assert(decl_eq(trait_selection_trait(s_def), tr))
    assert(type_eq(trait_selection_self_ty(s_def), UsesDefaults))
    assert(trait_selection_method_origin(s_def, 0) == ImplMemberOrigin::Override)
    assert(trait_selection_method_origin(s_def, 1) == ImplMemberOrigin::InheritedDefault)
    let _def_m = trait_selection_method(s_def, 1)
    assert(trait_selection_assoc_type_origin(s_def, 0) == ImplMemberOrigin::Override)
    assert(trait_selection_assoc_type_origin(s_def, 1) == ImplMemberOrigin::InheritedDefault)
    assert(type_eq(trait_selection_assoc_type(s_def, 1), u32))
    assert(trait_selection_assoc_const_origin(s_def, 0) == ImplMemberOrigin::InheritedDefault)

    // Selection overriding everything.
    let s_ovr = func_trait_selection(function_of(OverridesAll::defaulted))
    assert(trait_selection_status(s_ovr) == TraitSelectionStatus::Selected)
    assert(trait_selection_method_origin(s_ovr, 1) == ImplMemberOrigin::Override)
    assert(trait_selection_assoc_type_origin(s_ovr, 1) == ImplMemberOrigin::Override)
    assert(type_eq(trait_selection_assoc_type(s_ovr, 1), bool))
    assert(trait_selection_assoc_const_origin(s_ovr, 0) == ImplMemberOrigin::Override)

    // Instantiated predicate uses already-checked evidence -> Selected.
    let c_fn = function_of(constrained<UsesDefaults>)
    assert(!func_has_trait_selection(c_fn))
    assert(func_constraint_count(c_fn) == 1)
    let pred = func_constraint(c_fn, 0)
    assert(predicate_kind(pred) == PredicateKind::TraitBound)
    assert(decl_eq(predicate_trait(pred), tr))
    let s_pred = predicate_selection(pred)
    assert(trait_selection_status(s_pred) == TraitSelectionStatus::Selected)

    // Uninstantiated declaration predicate -> Assumed.
    let decl_fn = decl_as_func(func_decl(c_fn))
    let decl_pred = func_constraint(decl_fn, 0)
    let s_assumed = predicate_selection(decl_pred)
    assert(trait_selection_status(s_assumed) == TraitSelectionStatus::Assumed)
    assert(trait_selection_method_origin(s_assumed, 0) == ImplMemberOrigin::Assumed)

    // Const where-predicate is preserved as anchored opaque predicate.
    let b_decl = decl_as_func(func_decl(function_of(bounded<1>)))
    assert(func_constraint_count(b_decl) == 1)
    let b_pred = func_constraint(b_decl, 0)
    assert(predicate_kind(b_pred) == PredicateKind::Opaque)
    let _b_site = predicate_site(b_pred)

    let _dc = decl_constraint_count(tr)
    (1, [b'T', 0, 0, 0])
}
"#;

    let (db, consumer_url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("subject", subject_src, &[]),
            ("consumer", consumer_src, &[("subject", "../subject")]),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db, &consumer_url);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    let art = produce_ingot_const(&db, &consumer_url, "CHECK").expect("produce CHECK");
    assert_eq!(art.bytes, b"T");
}

#[test]
fn cross_ingot_wrapper_confinement_for_functions_and_traits() {
    let owner_src = r#"
use core::reflect::{EffectDecl, FuncItem, PredicateRef, Reflect, TraitSelection, func_constraint, func_declared_effect, func_trait_selection, function_of}

pub trait PubTrait {
    type Item = u32
    fn ping(self) -> u32 { 1 }
}
struct Secret {}
impl PubTrait for Secret {}

pub struct Log {}
fn secret_fn() uses (secret_name: Log) {}
fn secret_constrained<T: PubTrait>(_ x: T) -> u32 { 1 }

pub fn try_secret_fn() -> FuncItem uses (Reflect) {
    function_of(secret_fn)
}

pub fn try_secret_effect() -> EffectDecl uses (Reflect) {
    func_declared_effect(function_of(secret_fn), 0)
}

pub fn try_secret_pred() -> PredicateRef uses (Reflect) {
    func_constraint(function_of(secret_constrained<Secret>), 0)
}

pub fn leak_secret_sel() -> TraitSelection uses (Reflect) {
    func_trait_selection(function_of(Secret::ping))
}
"#;

    // 1. Every projection on leaked FuncItem, EffectDecl, PredicateRef, and TraitSelection must fail closed.
    let denied_exprs = [
        (
            "func_param_count",
            "use core::reflect::{Reflect, func_param_count}\npub const CHECK: (usize, [u8; 4]) uses (Reflect) = { let _ = func_param_count(owner::try_secret_fn())\n (1, [b'X', 0, 0, 0]) }",
        ),
        (
            "func_decl",
            "use core::reflect::{Reflect, func_decl}\npub const CHECK: (usize, [u8; 4]) uses (Reflect) = { let _ = func_decl(owner::try_secret_fn())\n (1, [b'X', 0, 0, 0]) }",
        ),
        (
            "func_eq",
            "use core::reflect::{Reflect, func_eq}\npub const CHECK: (usize, [u8; 4]) uses (Reflect) = { let f = owner::try_secret_fn()\n let _ = func_eq(f, f)\n (1, [b'X', 0, 0, 0]) }",
        ),
        (
            "func_is_instantiated",
            "use core::reflect::{Reflect, func_is_instantiated}\npub const CHECK: (usize, [u8; 4]) uses (Reflect) = { let _ = func_is_instantiated(owner::try_secret_fn())\n (1, [b'X', 0, 0, 0]) }",
        ),
        (
            "func_site",
            "use core::reflect::{Reflect, func_site}\npub const CHECK: (usize, [u8; 4]) uses (Reflect) = { let _ = func_site(owner::try_secret_fn())\n (1, [b'X', 0, 0, 0]) }",
        ),
        (
            "effect_decl_name",
            "use core::reflect::{Reflect, effect_decl_name}\npub const CHECK: (usize, [u8; 4]) uses (Reflect) = { let _ = effect_decl_name(owner::try_secret_effect())\n (1, [b'X', 0, 0, 0]) }",
        ),
        (
            "effect_decl_key_kind",
            "use core::reflect::{Reflect, effect_decl_key_kind}\npub const CHECK: (usize, [u8; 4]) uses (Reflect) = { let _ = effect_decl_key_kind(owner::try_secret_effect())\n (1, [b'X', 0, 0, 0]) }",
        ),
        (
            "effect_decl_site",
            "use core::reflect::{Reflect, effect_decl_site}\npub const CHECK: (usize, [u8; 4]) uses (Reflect) = { let _ = effect_decl_site(owner::try_secret_effect())\n (1, [b'X', 0, 0, 0]) }",
        ),
        (
            "predicate_kind",
            "use core::reflect::{Reflect, predicate_kind}\npub const CHECK: (usize, [u8; 4]) uses (Reflect) = { let _ = predicate_kind(owner::try_secret_pred())\n (1, [b'X', 0, 0, 0]) }",
        ),
        (
            "predicate_site",
            "use core::reflect::{Reflect, predicate_site}\npub const CHECK: (usize, [u8; 4]) uses (Reflect) = { let _ = predicate_site(owner::try_secret_pred())\n (1, [b'X', 0, 0, 0]) }",
        ),
        (
            "trait_selection_self_ty",
            "use core::reflect::{Reflect, trait_selection_self_ty}\npub const CHECK: (usize, [u8; 4]) uses (Reflect) = { let _ = trait_selection_self_ty(owner::leak_secret_sel())\n (1, [b'X', 0, 0, 0]) }",
        ),
        (
            "trait_selection_method",
            "use core::reflect::{Reflect, trait_selection_method}\npub const CHECK: (usize, [u8; 4]) uses (Reflect) = { let _ = trait_selection_method(owner::leak_secret_sel(), 0)\n (1, [b'X', 0, 0, 0]) }",
        ),
    ];
    for (case, caller_src) in denied_exprs {
        let tmp = tempdir().unwrap();
        let (db, url) = setup_multi_ingot(
            tmp.path(),
            Target::Evm,
            &[
                ("owner", owner_src, &[]),
                ("caller", caller_src, &[("owner", "../owner")]),
            ],
            "caller",
        );
        assert!(
            produce_ingot_const(&db, &url, "CHECK").is_err(),
            "case `{case}`: consumer must not inspect private metadata from owner handle"
        );
    }

    // 2. Non-throwing status/origin projections report Denied / Unavailable cleanly.
    let tmp3 = tempdir().unwrap();
    let caller_status_src3 = r#"
use core::reflect::{ImplMemberOrigin, Reflect, TraitSelectionStatus, trait_selection_assoc_type_origin, trait_selection_method_origin, trait_selection_status}
pub const CHECK: (usize, [u8; 4]) uses (Reflect) = {
    let sel = owner::leak_secret_sel()
    assert(trait_selection_status(sel) == TraitSelectionStatus::Denied)
    assert(trait_selection_method_origin(sel, 0) == ImplMemberOrigin::Unavailable)
    assert(trait_selection_assoc_type_origin(sel, 0) == ImplMemberOrigin::Unavailable)
    (1, [b'D', 0, 0, 0])
}
"#;
    let (db3, url3) = setup_multi_ingot(
        tmp3.path(),
        Target::Evm,
        &[
            ("owner", owner_src, &[]),
            (
                "caller_status",
                caller_status_src3,
                &[("owner", "../owner")],
            ),
        ],
        "caller_status",
    );
    let (diags3, text3) = check_ingot_diags(&db3, &url3);
    assert!(diags3.is_empty(), "unexpected diagnostics:\n{text3}");
    let art3 = produce_ingot_const(&db3, &url3, "CHECK").expect("produce CHECK");
    assert_eq!(art3.bytes, b"D");
}

#[test]
fn ct_only_patch4_handles_reject_runtime_escape() {
    let handles = [
        "FuncItem",
        "PredicateRef",
        "EffectDecl",
        "EffectReq",
        "TraitSelection",
        "Body",
    ];
    for handle in handles {
        let tmp = tempdir().unwrap();
        let src = format!(
            "use core::reflect::{handle}\npub struct Bad {{ h: {handle} }}\npub contract C {{ x: Bad }}\n"
        );
        let (db, url) = setup_multi_ingot(tmp.path(), Target::Evm, &[("esc", &src, &[])], "esc");
        let (diags, text) = check_ingot_diags(&db, &url);
        assert!(
            !diags.is_empty(),
            "expected runtime escape rejection for {handle}"
        );
        assert!(
            text.contains("3-0099"),
            "expected error[3-0099] for {handle}, got:\n{text}"
        );
    }
}
