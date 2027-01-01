use std::{fs, process::Command};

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

fn check_ingot_full_diags(
    db: &DriverDataBase,
    ingot_url: &Url,
) -> (Vec<CompleteDiagnostic>, String) {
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
    let hir_has_errors = hir_diags.has_errors(db);
    diags.extend(hir_diags.finalize(db));
    drop(hir_diags);
    if !hir_has_errors {
        diags.extend(db.mir_diagnostics_for_top_mod(root_mod));
    }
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
fn declarations_identity_paths_visibility_and_wrapper_confinement() {
    let tmp = tempdir().unwrap();
    let def_src = r#"
pub mod alpha {
    pub struct Binding {
        pub value: u32,
    }
}

pub mod beta {
    pub struct Binding {
        pub value: bool,
    }
}

pub mod secret_owner {
    pub struct HiddenInner {
        x: u32,
        pub y: bool,
    }
    pub enum HiddenRec {
        OnlyPrivate { secret: u32 },
    }
    pub const CHECK_FROM_DEF: bool = true
}

pub use secret_owner::HiddenInner
pub use secret_owner::HiddenRec
"#;

    let wrapper_src = r#"
use core::reflect::{Reflect, Variant, all_fields_visible, decl_is_visible, decl_of, variant_all_fields_visible}

pub fn check_all_visible(_ t: Type) -> bool uses (Reflect) {
    all_fields_visible(t)
}

pub fn check_variant_visible(_ v: Variant) -> bool uses (Reflect) {
    variant_all_fields_visible(v)
}

pub fn check_decl_visible(_ t: Type) -> bool uses (Reflect) {
    decl_is_visible(decl_of(t))
}
"#;

    let consumer_src = r#"
use core::assert
use core::meta::{ident_byte_at, ident_eq, ident_len, ident_of}
use core::reflect::{
    DeclKind, DeclVisibility, Reflect,
    decl_eq, decl_is_visible, decl_kind, decl_name, decl_of, decl_path_len,
    decl_path_segment, decl_type, decl_visibility, type_eq, variant,
}
use def_pkg::alpha
use def_pkg::beta
use def_pkg::HiddenInner
use def_pkg::HiddenRec
use wrapper::{check_all_visible, check_decl_visible, check_variant_visible}

fn check() -> bool uses (Reflect) {
    let a = decl_of(alpha::Binding)
    let b = decl_of(beta::Binding)
    assert(ident_eq(decl_name(a), decl_name(b)))
    assert(!decl_eq(a, b))
    assert(decl_eq(a, decl_of(alpha::Binding)))
    assert(decl_kind(a) == DeclKind::Struct)
    assert(decl_visibility(a) == DeclVisibility::Public)
    assert(decl_is_visible(a))
    assert(decl_path_len(a) == 2)
    assert(ident_eq(decl_path_segment(a, 0), ident_of("def_pkg")))
    assert(ident_eq(decl_path_segment(a, 1), ident_of("alpha")))
    assert(decl_path_len(b) == 2)
    assert(ident_eq(decl_path_segment(b, 0), ident_of("def_pkg")))
    assert(ident_eq(decl_path_segment(b, 1), ident_of("beta")))
    assert(type_eq(decl_type(a), alpha::Binding))
    assert(type_eq(decl_type(b), beta::Binding))
    assert(!check_all_visible(HiddenInner))
    assert(!check_variant_visible(variant(HiddenRec, 0)))
    assert(check_decl_visible(alpha::Binding))
    true
}

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let ok = check()
    assert(ok)
    (1, [if ok { 1 } else { 0 }, 0, 0, 0])
}
"#;

    let (db, consumer_url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("def_pkg", def_src, &[]),
            ("wrapper", wrapper_src, &[]),
            (
                "consumer",
                consumer_src,
                &[("def_pkg", "../def_pkg"), ("wrapper", "../wrapper")],
            ),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db, &consumer_url);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    let art = produce_ingot_const(&db, &consumer_url, "OUT").expect("OUT artifact");
    assert_eq!(art.bytes, &[1]);
}

#[test]
fn module_view_siblings_aliases_reexports_and_confinement() {
    let tmp = tempdir().unwrap();
    let def_src = r#"
use core::meta::{Code, Generate, Item}
use core::reflect::Reflect

pub struct MakeGen {}
impl Generate for MakeGen {
    fn generate() -> Code<Item> uses (Reflect) {
        quote {
            pub struct Generated {
                pub y: bool,
            }
            pub struct GlobOnly {
                pub z: u32,
            }
        }
    }
}

pub mod other {
    pub struct Target {
        pub t: u32,
    }
}

pub mod api {
    pub struct Authored {
        pub x: u32,
    }
    pub mod gen with (super::MakeGen)
    // Glob written BEFORE named re-export to verify Def > Named > Glob precedence.
    pub use gen::*
    pub use super::other::Target as Generated
    pub type AuthoredAlias = Authored
    pub use super::other::Target as RenamedTarget
    struct Secret {
        s: u32,
    }
    use super::other::Target as PrivateUse
    pub mod child {
        pub struct Deep {
            pub d: u32,
        }
    }
}

mod hidden {
    pub struct Exported {
        pub v: u32,
    }
    pub struct OtherPub {
        pub w: u32,
    }
}
pub use hidden::Exported
"#;

    let consumer_src = r#"
use core::assert
use core::meta::{ident_eq, ident_of}
use core::reflect::{
    DeclKind, ModuleEntryKind, Reflect,
    decl_as_module, decl_eq, decl_kind, decl_of, decl_type,
    module_entry_count, module_entry_decl, module_entry_kind, module_entry_name,
    type_eq, type_module,
}
use def_pkg::api
use def_pkg::other

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let m = type_module(api::Authored)
    let n = module_entry_count(m)
    var seen_authored: usize = 0
    var seen_generated_named_shadow: usize = 0
    var seen_glob_only: usize = 0
    var seen_alias: usize = 0
    var seen_reexport: usize = 0
    var seen_child: usize = 0
    var seen_secret: usize = 0
    var seen_private_use: usize = 0
    var seen_deep: usize = 0
    for i in 0 .. n {
        let name = module_entry_name(m, i)
        let ek = module_entry_kind(m, i)
        let ed = module_entry_decl(m, i)
        if ident_eq(name, ident_of("Authored")) {
            seen_authored += 1
            assert(ek == ModuleEntryKind::Definition)
            assert(decl_eq(ed, decl_of(api::Authored)))
        } else if ident_eq(name, ident_of("Generated")) {
            seen_generated_named_shadow += 1
            assert(ek == ModuleEntryKind::ReExport)
            assert(decl_eq(ed, decl_of(other::Target)))
        } else if ident_eq(name, ident_of("GlobOnly")) {
            seen_glob_only += 1
            assert(ek == ModuleEntryKind::ReExport)
            assert(decl_eq(ed, decl_of(api::gen::GlobOnly)))
        } else if ident_eq(name, ident_of("AuthoredAlias")) {
            seen_alias += 1
            assert(ek == ModuleEntryKind::Alias)
            assert(decl_kind(ed) == DeclKind::TypeAlias)
            assert(type_eq(decl_type(ed), api::Authored))
        } else if ident_eq(name, ident_of("RenamedTarget")) {
            seen_reexport += 1
            assert(ek == ModuleEntryKind::ReExport)
            assert(decl_eq(ed, decl_of(other::Target)))
        } else if ident_eq(name, ident_of("child")) {
            seen_child += 1
            assert(decl_kind(ed) == DeclKind::Mod)
            let cm = decl_as_module(ed)
            assert(module_entry_count(cm) == 1)
            assert(ident_eq(module_entry_name(cm, 0), ident_of("Deep")))
        } else if ident_eq(name, ident_of("Secret")) {
            seen_secret += 1
        } else if ident_eq(name, ident_of("PrivateUse")) {
            seen_private_use += 1
        } else if ident_eq(name, ident_of("Deep")) {
            seen_deep += 1
        }
    }
    assert(seen_authored == 1)
    assert(seen_generated_named_shadow == 1)
    assert(seen_glob_only == 1)
    assert(seen_alias == 1)
    assert(seen_reexport == 1)
    assert(seen_child == 1)
    assert(seen_secret == 0)
    assert(seen_private_use == 0)
    assert(seen_deep == 0)
    (1, [1, 0, 0, 0])
}
"#;

    let (db, consumer_url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("def_pkg", def_src, &[]),
            ("consumer", consumer_src, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db, &consumer_url);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    let art = produce_ingot_const(&db, &consumer_url, "OUT").expect("OUT artifact");
    assert_eq!(art.bytes, &[1]);

    // Verify private defining module cannot be opened via re-exported pub struct.
    let tmp_priv = tempdir().unwrap();
    let priv_consumer = r#"
use core::reflect::{Reflect, module_entry_count, type_module}
use def_pkg::Exported

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let m = type_module(Exported)
    (1, [if module_entry_count(m) > 0 { 1 } else { 0 }, 0, 0, 0])
}
"#;
    let (db_p, url_p) = setup_multi_ingot(
        tmp_priv.path(),
        Target::Evm,
        &[
            ("def_pkg", def_src, &[]),
            ("consumer", priv_consumer, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let err = produce_ingot_const(&db_p, &url_p, "OUT").unwrap_err();
    assert!(
        err.contains("not accessible from caller scope"),
        "expected access denial, got:\n{err}"
    );
}

#[test]
fn adt_completeness_arrays_and_int_structure_across_targets() {
    let tmp = tempdir().unwrap();
    let def_src = r#"
pub enum Shape {
    Unit,
    Tuple(u32, bool),
    MixedRecord {
        pub ok: u32,
        secret: bool,
    },
    AllPrivateRecord {
        secret: u32,
    },
}
"#;
    let consumer_src_evm = r#"
use core::assert
use core::reflect::{
    GenericParamKind, Reflect,
    app_arg_kind, array_elem, array_len, const_arg_as_usize, const_arg_status,
    ConstArgStatus, app_const_arg, field_index, field_is_named,
    int_bit_width, int_is_pointer_sized, int_is_signed,
    is_record_variant, is_tuple_variant, is_unit_variant,
    type_eq, variant, variant_all_fields_visible, variant_field, variant_field_count,
}
use def_pkg::Shape

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let v0 = variant(Shape, 0)
    assert(is_unit_variant(v0))
    assert(variant_field_count(v0) == 0)
    assert(variant_all_fields_visible(v0))

    let v1 = variant(Shape, 1)
    assert(is_tuple_variant(v1))
    assert(variant_field_count(v1) == 2)
    assert(variant_all_fields_visible(v1))
    assert(!field_is_named(variant_field(v1, 0)))
    assert(field_index(variant_field(v1, 0)) == 0)
    assert(!field_is_named(variant_field(v1, 1)))
    assert(field_index(variant_field(v1, 1)) == 1)

    let v2 = variant(Shape, 2)
    assert(is_record_variant(v2))
    assert(variant_field_count(v2) == 1)
    assert(!variant_all_fields_visible(v2))
    assert(field_is_named(variant_field(v2, 0)))
    assert(field_index(variant_field(v2, 0)) == 0)

    let v3 = variant(Shape, 3)
    assert(is_record_variant(v3))
    assert(!is_unit_variant(v3))
    assert(variant_field_count(v3) == 0)
    assert(!variant_all_fields_visible(v3))

    assert(type_eq(array_elem([u32; 4]), u32))
    assert(array_len([u32; 4]) == 4)
    assert(app_arg_kind([u32; 4], 0) == GenericParamKind::Type)
    assert(app_arg_kind([u32; 4], 1) == GenericParamKind::Const)
    let len_arg = app_const_arg([u32; 4], 1)
    assert(const_arg_status(len_arg) == ConstArgStatus::Value)
    assert(const_arg_as_usize(len_arg) == 4)

    assert(int_bit_width(u8) == 8 && !int_is_signed(u8) && !int_is_pointer_sized(u8))
    assert(int_bit_width(i32) == 32 && int_is_signed(i32) && !int_is_pointer_sized(i32))
    assert(int_bit_width(u256) == 256 && !int_is_signed(u256) && !int_is_pointer_sized(u256))
    assert(int_bit_width(usize) == 256 && !int_is_signed(usize) && int_is_pointer_sized(usize))
    assert(int_bit_width(isize) == 256 && int_is_signed(isize) && int_is_pointer_sized(isize))
    (1, [1, 0, 0, 0])
}
"#;
    let (db_e, url_e) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("def_pkg", def_src, &[]),
            ("consumer", consumer_src_evm, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db_e, &url_e);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    assert_eq!(
        produce_ingot_const(&db_e, &url_e, "OUT").unwrap().bytes,
        &[1]
    );

    // On Wasm target, pointer-sized ints report 32 bits.
    let tmp_w = tempdir().unwrap();
    let consumer_src_wasm = r#"
use core::assert
use core::reflect::{Reflect, int_bit_width, int_is_pointer_sized, int_is_signed}

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    assert(int_bit_width(usize) == 32 && !int_is_signed(usize) && int_is_pointer_sized(usize))
    assert(int_bit_width(isize) == 32 && int_is_signed(isize) && int_is_pointer_sized(isize))
    (1, [1, 0, 0, 0])
}
"#;
    let (db_w, url_w) = setup_multi_ingot(
        tmp_w.path(),
        Target::Wasm,
        &[("consumer", consumer_src_wasm, &[])],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db_w, &url_w);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    assert_eq!(
        produce_ingot_const(&db_w, &url_w, "OUT").unwrap().bytes,
        &[1]
    );
}

#[test]
fn generic_binders_higher_kinded_buf_const_and_aliasing_partial_app() {
    let tmp = tempdir().unwrap();
    let def_src = r#"
pub struct Wrap<T> {
    pub inner: T,
}

pub struct Hk<F: * -> *, A> {
    pub value: F<A>,
}

pub struct Hold<F: * -> *> {}

pub struct Pair<A, B> {
    pub first: A,
    pub second: B,
    pub nested: Hold<Pair<B>>,
}

pub struct Buf<T, const N: usize> {
    pub data: [T; N],
}

pub struct OtherBuf<T, const N: usize> {
    pub data: [T; N],
}

pub struct BigConst<const N: u256> {}
"#;
    let consumer_src = r#"
use core::assert
use core::meta::{ident_eq, ident_of}
use core::reflect::{
    ConstArgStatus, GenericParamKind, KindTag, Reflect,
    app_arg_count, app_arg_kind, app_const_arg, app_type_arg, arity,
    array_elem, const_arg_as_u256, const_arg_as_usize, const_arg_eq,
    const_arg_fits_usize, const_arg_param_name, const_arg_status,
    decl_generic_param_const, decl_generic_param_const_ty, decl_generic_param_count,
    decl_generic_param_kind, decl_generic_param_name, decl_generic_param_ty,
    decl_of, decl_open_type, field_type, kind_arity, kind_const_ty, kind_eq,
    kind_param, kind_result, kind_tag, parameter, type_eq, type_kind,
}
use def_pkg::{BigConst, Buf, Hk, OtherBuf, Pair, Wrap}

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    // Higher-kinded parameter inspection without forcing layout.
    let hk_d = decl_of(Hk)
    assert(decl_generic_param_count(hk_d) == 2)
    let f_param = decl_generic_param_ty(hk_d, 0)
    let f_kind = type_kind(f_param)
    assert(kind_tag(f_kind) == KindTag::Arrow)
    assert(kind_arity(f_kind) == 1)
    assert(kind_tag(kind_param(f_kind)) == KindTag::Star)
    assert(kind_tag(kind_result(f_kind)) == KindTag::Star)
    assert(kind_eq(f_kind, type_kind(Wrap)))
    assert(type_eq(app_type_arg(Hk<Wrap, u32>, 0), Wrap))
    assert(type_eq(app_type_arg(Hk<Wrap, u32>, 1), u32))

    // Buf<T, const N: usize>: unapplied, open, partial, and fully applied.
    let buf_d = decl_of(Buf)
    let other_d = decl_of(OtherBuf)
    assert(decl_generic_param_count(buf_d) == 2)
    assert(decl_generic_param_kind(buf_d, 0) == GenericParamKind::Type)
    assert(decl_generic_param_kind(buf_d, 1) == GenericParamKind::Const)
    assert(ident_eq(decl_generic_param_name(buf_d, 0), ident_of("T")))
    assert(ident_eq(decl_generic_param_name(buf_d, 1), ident_of("N")))
    assert(type_eq(decl_generic_param_const_ty(buf_d, 1), usize))

    let buf_t = decl_generic_param_ty(buf_d, 0)
    let buf_n = decl_generic_param_const(buf_d, 1)
    let other_n = decl_generic_param_const(other_d, 1)
    assert(const_arg_status(buf_n) == ConstArgStatus::Param)
    assert(ident_eq(const_arg_param_name(buf_n), ident_of("N")))
    assert(const_arg_eq(buf_n, buf_n))
    assert(!const_arg_eq(buf_n, other_n))

    let buf_open = decl_open_type(buf_d)
    let data_ty = field_type(buf_open, 0)
    assert(type_eq(array_elem(data_ty), buf_t))
    assert(const_arg_eq(app_const_arg(data_ty, 1), buf_n))

    assert(app_arg_count(Buf<u32>) == 1)
    assert(arity(Buf<u32>) == 1)
    let partial_k = type_kind(Buf<u32>)
    assert(kind_tag(partial_k) == KindTag::ConstArrow)
    assert(type_eq(kind_const_ty(partial_k), usize))

    let full: Type = Buf<u32, 8>
    assert(app_arg_count(full) == 2)
    assert(app_arg_kind(full, 0) == GenericParamKind::Type)
    assert(app_arg_kind(full, 1) == GenericParamKind::Const)
    assert(type_eq(app_type_arg(full, 0), u32))
    let n8 = app_const_arg(full, 1)
    assert(const_arg_status(n8) == ConstArgStatus::Value)
    assert(const_arg_fits_usize(n8))
    assert(const_arg_as_usize(n8) == 8)
    assert(const_arg_as_u256(n8) == 8)

    // Partial application whose supplied argument aliases another formal.
    let nested = app_type_arg(field_type(Pair<u8>, 2), 0)
    let b = parameter(Pair, 1)
    assert(app_arg_count(nested) == 1)
    assert(arity(nested) == 1)
    assert(type_eq(app_type_arg(nested, 0), b))
    assert(!type_eq(nested, Pair<b, b>))

    // Large u256 const fits target usize on EVM (256-bit).
    let big = app_const_arg(BigConst<1099511627776>, 0)
    assert(const_arg_fits_usize(big))
    assert(const_arg_as_u256(big) == 1099511627776)
    (1, [1, 0, 0, 0])
}
"#;
    let (db_e, url_e) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("def_pkg", def_src, &[]),
            ("consumer", consumer_src, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db_e, &url_e);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    assert_eq!(
        produce_ingot_const(&db_e, &url_e, "OUT").unwrap().bytes,
        &[1]
    );

    // On Wasm target (32-bit usize), 2^40 does NOT fit usize.
    let tmp_w = tempdir().unwrap();
    let wasm_consumer = r#"
use core::assert
use core::reflect::{Reflect, app_const_arg, const_arg_as_u256, const_arg_fits_usize}
use def_pkg::BigConst

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let big = app_const_arg(BigConst<1099511627776>, 0)
    assert(!const_arg_fits_usize(big))
    assert(const_arg_as_u256(big) == 1099511627776)
    (1, [1, 0, 0, 0])
}
"#;
    let (db_w, url_w) = setup_multi_ingot(
        tmp_w.path(),
        Target::Wasm,
        &[
            ("def_pkg", def_src, &[]),
            ("consumer", wasm_consumer, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db_w, &url_w);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    assert_eq!(
        produce_ingot_const(&db_w, &url_w, "OUT").unwrap().bytes,
        &[1]
    );

    // Misusing const slot through app_type_arg fails closed.
    let tmp_err = tempdir().unwrap();
    let err_consumer = r#"
use core::reflect::{Reflect, app_type_arg}
use def_pkg::Buf

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let _ = app_type_arg(Buf<u32, 8>, 1)
    (1, [1, 0, 0, 0])
}
"#;
    let (db_err, url_err) = setup_multi_ingot(
        tmp_err.path(),
        Target::Evm,
        &[
            ("def_pkg", def_src, &[]),
            ("consumer", err_consumer, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let err = produce_ingot_const(&db_err, &url_err, "OUT").unwrap_err();
    assert!(err.contains("const generic argument"), "got:\n{err}");

    // Non-nominal decl_of, opaque formal layout/fields, symbolic array_len, and type-arg-as-const all fail closed.
    let fail_cases = [
        (
            "use core::reflect::{Reflect, decl_of}\npub const OUT: (usize, [u8; 4]) uses (Reflect) = { let _ = decl_of(u32)\n (1, [1,0,0,0]) }",
            "non-nominal",
        ),
        (
            "use core::reflect::{Reflect, decl_generic_param_ty, decl_of, size_of}\nuse def_pkg::Hk\npub const OUT: (usize, [u8; 4]) uses (Reflect) = { let f = decl_generic_param_ty(decl_of(Hk), 0)\n let _ = size_of(f)\n (1, [1,0,0,0]) }",
            "opaque type parameter",
        ),
        (
            "use core::reflect::{Reflect, decl_generic_param_ty, decl_of, field_count}\nuse def_pkg::Hk\npub const OUT: (usize, [u8; 4]) uses (Reflect) = { let f = decl_generic_param_ty(decl_of(Hk), 0)\n let _ = field_count(f)\n (1, [1,0,0,0]) }",
            "opaque type parameter",
        ),
        (
            "use core::reflect::{Reflect, array_len, decl_of, decl_open_type, field_type}\nuse def_pkg::Buf\npub const OUT: (usize, [u8; 4]) uses (Reflect) = { let _ = array_len(field_type(decl_open_type(decl_of(Buf)), 0))\n (1, [1,0,0,0]) }",
            "not a concrete",
        ),
        (
            "use core::reflect::{Reflect, app_const_arg}\nuse def_pkg::Buf\npub const OUT: (usize, [u8; 4]) uses (Reflect) = { let _ = app_const_arg(Buf<u32, 8>, 0)\n (1, [1,0,0,0]) }",
            "requires a const generic argument",
        ),
        (
            "use core::reflect::{Reflect, int_bit_width}\npub const OUT: (usize, [u8; 4]) uses (Reflect) = { let _ = int_bit_width(bool)\n (1, [1,0,0,0]) }",
            "primitive integer",
        ),
    ];
    for (src, needle) in fail_cases {
        let tmp_case = tempdir().unwrap();
        let (db_c, url_c) = setup_multi_ingot(
            tmp_case.path(),
            Target::Evm,
            &[
                ("def_pkg", def_src, &[]),
                ("consumer", src, &[("def_pkg", "../def_pkg")]),
            ],
            "consumer",
        );
        let err = produce_ingot_const(&db_c, &url_c, "OUT").unwrap_err();
        assert!(err.contains(needle), "expected `{needle}` in:\n{err}");
    }
}

#[test]
fn pending_generated_module_view_fails_closed() {
    let tmp = tempdir().unwrap();
    let src = r#"
use core::meta::{Code, Generate, Item}
use core::reflect::{Reflect, module_entry_count, type_module}

pub struct Anchor {}

pub struct Inspector {}
impl Generate for Inspector {
    fn generate() -> Code<Item> uses (Reflect) {
        let m = type_module(Anchor)
        let _ = module_entry_count(m)
        quote { pub struct Done {} }
    }
}

pub mod pending_mod with (Inspector)
"#;
    let (db, url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[("pend_pkg", src, &[])],
        "pend_pkg",
    );
    let (diags, text) = check_ingot_diags(&db, &url);
    assert!(
        !diags.is_empty() && text.contains("pending generated"),
        "expected unfinalized/pending module error, got:\n{text}"
    );
}

#[test]
fn attribute_payloads_forms_and_duplicate_rename_diagnostic() {
    let tmp = tempdir().unwrap();
    let def_src = r#"
#[tag]
#[tag()]
#[tag = "hello\nα"]
#[ns::meta(k::sub = 42, flag, sym = foo)]
#[expr_attr = 1 + 2]
pub struct Annotated {
    pub x: u32,
}

#[lean(rename = "alpha", rename = "beta")]
pub struct DupRename {
    pub y: u32,
}
"#;
    let consumer_src = r#"
use core::assert
use core::meta::{ident_eq, ident_of}
use core::reflect::{
    AttrForm, AttrValueKind, Reflect,
    attr_arg_count, attr_arg_has_key, attr_arg_has_value, attr_arg_key_len,
    attr_arg_key_segment, attr_arg_value, attr_form, attr_has_args, attr_has_value,
    attr_path_len, attr_path_segment, attr_val_fits_usize, attr_val_ident, attr_val_kind,
    attr_val_str_byte_at, attr_val_str_len, attr_val_usize, attr_value,
    type_attr, type_attr_count,
}
use def_pkg::Annotated

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    assert(type_attr_count(Annotated) == 5)

    let a0 = type_attr(Annotated, 0)
    assert(attr_form(a0) == AttrForm::Bare)
    assert(!attr_has_args(a0) && !attr_has_value(a0))

    let a1 = type_attr(Annotated, 1)
    assert(attr_form(a1) == AttrForm::Call)
    assert(attr_has_args(a1) && attr_arg_count(a1) == 0)

    let a2 = type_attr(Annotated, 2)
    assert(attr_form(a2) == AttrForm::Value)
    assert(attr_has_value(a2))
    let v2 = attr_value(a2)
    assert(attr_val_kind(v2) == AttrValueKind::Str)
    let expected: [u8; 8] = "hello\nα"
    assert(attr_val_str_len(v2) == 8)
    for i in 0 .. 8 {
        assert(attr_val_str_byte_at(v2, i) == expected[i])
    }

    let a3 = type_attr(Annotated, 3)
    assert(attr_form(a3) == AttrForm::Call)
    assert(attr_path_len(a3) == 2)
    assert(ident_eq(attr_path_segment(a3, 0), ident_of("ns")))
    assert(ident_eq(attr_path_segment(a3, 1), ident_of("meta")))
    assert(attr_arg_count(a3) == 3)

    assert(attr_arg_has_key(a3, 0) && attr_arg_key_len(a3, 0) == 2)
    assert(ident_eq(attr_arg_key_segment(a3, 0, 0), ident_of("k")))
    assert(ident_eq(attr_arg_key_segment(a3, 0, 1), ident_of("sub")))
    assert(attr_arg_has_value(a3, 0))
    let v30 = attr_arg_value(a3, 0)
    assert(attr_val_kind(v30) == AttrValueKind::Int)
    assert(attr_val_fits_usize(v30))
    assert(attr_val_usize(v30) == 42)

    assert(attr_arg_has_key(a3, 1) && !attr_arg_has_value(a3, 1))
    assert(attr_val_kind(attr_arg_value(a3, 1)) == AttrValueKind::None)

    assert(attr_arg_has_key(a3, 2) && attr_arg_has_value(a3, 2))
    let v32 = attr_arg_value(a3, 2)
    assert(attr_val_kind(v32) == AttrValueKind::Ident)
    assert(ident_eq(attr_val_ident(v32), ident_of("foo")))

    let a4 = type_attr(Annotated, 4)
    assert(attr_form(a4) == AttrForm::Value)
    assert(attr_has_value(a4))
    assert(attr_val_kind(attr_value(a4)) == AttrValueKind::Opaque)
    (1, [1, 0, 0, 0])
}
"#;
    let (db, url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("def_pkg", def_src, &[]),
            ("consumer", consumer_src, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db, &url);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    assert_eq!(produce_ingot_const(&db, &url, "OUT").unwrap().bytes, &[1]);

    // Duplicate rename key diagnostic must anchor at the second rename argument!
    let tmp_dup = tempdir().unwrap();
    let dup_consumer = r#"
use core::meta::{DiagSite, fail, ident_eq, ident_of}
use core::reflect::{
    Reflect, attr_arg_count, attr_arg_key_len, attr_arg_key_segment, attr_arg_site,
    attr_path_len, attr_path_segment, type_attr, type_attr_count,
}
use def_pkg::DupRename

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    for i in 0 .. type_attr_count(DupRename) {
        let a = type_attr(DupRename, i)
        if attr_path_len(a) == 1 && ident_eq(attr_path_segment(a, 0), ident_of("lean")) {
            var seen_rename: bool = false
            for j in 0 .. attr_arg_count(a) {
                if attr_arg_key_len(a, j) == 1
                    && ident_eq(attr_arg_key_segment(a, j, 0), ident_of("rename"))
                {
                    if seen_rename {
                        fail(DiagSite::Site(attr_arg_site(a, j)), "duplicate lean rename key")
                    }
                    seen_rename = true
                }
            }
        }
    }
    (1, [1, 0, 0, 0])
}
"#;
    let (db_d, url_d) = setup_multi_ingot(
        tmp_dup.path(),
        Target::Evm,
        &[
            ("def_pkg", def_src, &[]),
            ("consumer", dup_consumer, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let err = produce_ingot_const(&db_d, &url_d, "OUT").unwrap_err();
    assert!(err.contains("duplicate lean rename key"), "got:\n{err}");
    assert!(
        err.contains("rename = \"beta\""),
        "expected anchor at second rename arg, got:\n{err}"
    );

    // Target-exact attr_val_fits_usize check: 2^40 fits EVM usize (256-bit) but not Wasm usize (32-bit).
    let big_def = "#[limit(n = 1099511627776)]\npub struct BigAttr {}\n";
    let big_evm = r#"
use core::assert
use core::reflect::{Reflect, attr_arg_value, attr_val_fits_usize, type_attr}
use def_pkg::BigAttr
pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    assert(attr_val_fits_usize(attr_arg_value(type_attr(BigAttr, 0), 0)))
    (1, [1, 0, 0, 0])
}
"#;
    let big_wasm = r#"
use core::assert
use core::reflect::{Reflect, attr_arg_value, attr_val_fits_usize, type_attr}
use def_pkg::BigAttr
pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    assert(!attr_val_fits_usize(attr_arg_value(type_attr(BigAttr, 0), 0)))
    (1, [1, 0, 0, 0])
}
"#;
    let tmp_be = tempdir().unwrap();
    let (db_be, url_be) = setup_multi_ingot(
        tmp_be.path(),
        Target::Evm,
        &[
            ("def_pkg", big_def, &[]),
            ("consumer", big_evm, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    assert_eq!(
        produce_ingot_const(&db_be, &url_be, "OUT").unwrap().bytes,
        &[1]
    );
    let tmp_bw = tempdir().unwrap();
    let (db_bw, url_bw) = setup_multi_ingot(
        tmp_bw.path(),
        Target::Wasm,
        &[
            ("def_pkg", big_def, &[]),
            ("consumer", big_wasm, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    assert_eq!(
        produce_ingot_const(&db_bw, &url_bw, "OUT").unwrap().bytes,
        &[1]
    );
}

#[test]
fn ct_only_handles_reject_runtime_escape() {
    for ty_name in ["Decl", "ModuleView", "KindView", "ConstArg", "AttrVal"] {
        let tmp = tempdir().unwrap();
        let src = format!(
            "use core::reflect::{ty_name}\npub struct Bad {{ pub handle: {ty_name} }}\npub contract C {{ x: Bad }}\n"
        );
        let (db, url) = setup_multi_ingot(
            tmp.path(),
            Target::Evm,
            &[("escape_pkg", &src, &[])],
            "escape_pkg",
        );
        let (diags, text) = check_ingot_diags(&db, &url);
        assert!(
            !diags.is_empty() && text.contains("3-0099"),
            "expected error[3-0099] for {ty_name}, got:\n{text}"
        );
    }
}

fn lean_generic_consumer_src() -> &'static str {
    r#"
use core::meta::{
    DiagSite, Ident, fail, fail_range, ident_byte_at, ident_eq, ident_len, ident_of,
}
use core::num::IntDowncast
use core::option::Option
use core::reflect::{
    AttrValue, Decl, FieldLabel, GenericArg, GenericParam, Reflect,
    array_elem, attr_arg_count, attr_arg_key_len, attr_arg_key_segment, attr_arg_site,
    attr_arg_val, attr_path_len, attr_path_segment, attr_val_str_byte_at, attr_val_str_len,
    attr_value_view, const_arg_param_name, const_arg_ty, decl_attr, decl_attr_count, decl_eq,
    decl_generic_param, decl_generic_param_count, decl_name, decl_of, decl_open_type,
    decl_path_len, decl_path_segment, decl_site, field, field_count, field_label, field_ty,
    int_bit_width,
    int_is_signed, kind_shape, KindShape, type_arg, type_attr, type_attr_count, type_eq,
    type_kind, type_shape, TypeShape,
}
use def_pkg::alpha
use def_pkg::beta
use def_pkg::{Buf, Renamed}

fn is_ascii_alnum(_ b: u8) -> bool {
    (b >= 48 && b <= 57) || (b >= 65 && b <= 90) || (b >= 97 && b <= 122)
}

fn hex_upper(_ nibble: u8) -> u8 {
    if nibble < 10 { 48 + nibble } else { 65 + (nibble - 10) }
}

fn push_byte(_ buf: mut [u8; 2048], _ pos: mut usize, _ b: u8) {
    buf[pos] = b
    pos += 1
}

fn push_str<const N: usize>(_ buf: mut [u8; 2048], _ pos: mut usize, _ s: [u8; N]) {
    for i in 0 .. N {
        push_byte(mut buf, mut pos, s[i])
    }
}

fn push_escaped_ident(_ buf: mut [u8; 2048], _ pos: mut usize, _ id: Ident) {
    push_str(mut buf, mut pos, "fe_")
    let n = ident_len(id)
    for i in 0 .. n {
        let b = ident_byte_at(id, i)
        if is_ascii_alnum(b) {
            push_byte(mut buf, mut pos, b)
        } else {
            push_byte(mut buf, mut pos, 95)
            push_byte(mut buf, mut pos, hex_upper(b / 16))
            push_byte(mut buf, mut pos, hex_upper(b % 16))
        }
    }
}

fn push_qualified_decl(_ buf: mut [u8; 2048], _ pos: mut usize, _ d: Decl) uses (Reflect) {
    let plen = decl_path_len(d)
    for i in 0 .. plen {
        push_escaped_ident(mut buf, mut pos, decl_path_segment(d, i))
        push_str(mut buf, mut pos, ".")
    }
    var has_rename: bool = false
    for i in 0 .. decl_attr_count(d) {
        let a = decl_attr(d, i)
        if attr_path_len(a) == 1 && ident_eq(attr_path_segment(a, 0), ident_of("lean")) {
            for j in 0 .. attr_arg_count(a) {
                if attr_arg_key_len(a, j) == 1
                    && ident_eq(attr_arg_key_segment(a, j, 0), ident_of("rename"))
                {
                    if has_rename {
                        fail(DiagSite::Site(attr_arg_site(a, j)), "duplicate rename")
                    }
                    let v = match attr_arg_val(a, j) {
                        Option::Some(val) => match attr_value_view(val) {
                            AttrValue::Str(s) => s,
                            _ => fail(DiagSite::Site(attr_arg_site(a, j)), "rename expects string"),
                        },
                        Option::None => fail(DiagSite::Site(attr_arg_site(a, j)), "rename expects string"),
                    }
                    push_str(mut buf, mut pos, "fe_")
                    for k in 0 .. attr_val_str_len(v) {
                        let b = attr_val_str_byte_at(v, k)
                        if is_ascii_alnum(b) {
                            push_byte(mut buf, mut pos, b)
                        } else {
                            push_byte(mut buf, mut pos, 95)
                            push_byte(mut buf, mut pos, hex_upper(b / 16))
                            push_byte(mut buf, mut pos, hex_upper(b % 16))
                        }
                    }
                    has_rename = true
                }
            }
        }
    }
    if !has_rename {
        push_escaped_ident(mut buf, mut pos, decl_name(d))
    }
}

fn push_lean_ty(_ buf: mut [u8; 2048], _ pos: mut usize, _ t: Type) uses (Reflect) {
    if type_eq(t, bool) {
        push_str(mut buf, mut pos, "Bool")
    } else if int_bit_width(t) == 32 && !int_is_signed(t) {
        push_str(mut buf, mut pos, "UInt32")
    } else {
        fail(DiagSite::Type(t), "unsupported type")
    }
}

fn emit_simple_struct(_ buf: mut [u8; 2048], _ pos: mut usize, _ t: Type) uses (Reflect) {
    assert(type_shape(t) == TypeShape::Struct)
    push_str(mut buf, mut pos, "structure ")
    push_qualified_decl(mut buf, mut pos, decl_of(t))
    push_str(mut buf, mut pos, " where\n")
    let n = field_count(t)
    for i in 0 .. n {
        let f = field(t, i)
        push_str(mut buf, mut pos, "  ")
        match field_label(f) {
            FieldLabel::Named(id) => push_escaped_ident(mut buf, mut pos, id),
            FieldLabel::Positional(_) => fail(DiagSite::Field(f), "expected named field"),
        }
        push_str(mut buf, mut pos, " : ")
        push_lean_ty(mut buf, mut pos, field_ty(f))
        push_str(mut buf, mut pos, "\n")
    }
    push_str(mut buf, mut pos, "\n")
}

fn emit_generic_buf(_ buf: mut [u8; 2048], _ pos: mut usize) uses (Reflect) {
    let d = decl_of(Buf)
    let open = decl_open_type(d)
    assert(decl_generic_param_count(d) == 2)
    let (t_name, t_param) = match decl_generic_param(d, 0) {
        GenericParam::Type(name, ty) => (name, ty),
        GenericParam::Const(_, _) => {
            assert(false)
            (decl_name(d), u8)
        },
    }
    let n_const = match decl_generic_param(d, 1) {
        GenericParam::Type(_, _) => {
            fail(DiagSite::Site(decl_site(d)), "expected const param")
        },
        GenericParam::Const(_, c) => c,
    }
    assert(type_eq(const_arg_ty(n_const), usize))
    match kind_shape(type_kind(t_param)) {
        KindShape::Star => {},
        _ => assert(false),
    }
    let data_field = field(open, 0)
    let data_ty = field_ty(data_field)
    assert(type_eq(array_elem(data_ty), t_param))
    let n_name = match type_arg(data_ty, 1) {
        GenericArg::Type(_) => fail(DiagSite::Field(data_field), "expected const arg"),
        GenericArg::Const(c) => const_arg_param_name(c),
    }
    push_str(mut buf, mut pos, "structure ")
    push_qualified_decl(mut buf, mut pos, d)
    push_str(mut buf, mut pos, " (")
    push_escaped_ident(mut buf, mut pos, t_name)
    push_str(mut buf, mut pos, " : Type) (")
    push_escaped_ident(mut buf, mut pos, n_name)
    push_str(mut buf, mut pos, " : Nat) where\n  ")
    match field_label(data_field) {
        FieldLabel::Named(id) => push_escaped_ident(mut buf, mut pos, id),
        FieldLabel::Positional(_) => fail(DiagSite::Field(data_field), "expected named field"),
    }
    push_str(mut buf, mut pos, " : List ")
    push_escaped_ident(mut buf, mut pos, t_name)
    push_str(mut buf, mut pos, "\n")
}

pub const LEAN_OUT: (usize, [u8; 2048]) uses (Reflect) = {
    var out: [u8; 2048] = [0; 2048]
    var pos: usize = 0
    emit_simple_struct(mut out, mut pos, alpha::Binding)
    emit_simple_struct(mut out, mut pos, beta::Binding)
    emit_simple_struct(mut out, mut pos, Renamed)
    emit_generic_buf(mut out, mut pos)
    (pos, out)
}
"#
}

const LEAN_MODEL_DEF_SRC: &str = r#"
pub mod alpha {
    pub struct Binding {
        pub count: u32,
    }
}
pub mod beta {
    pub struct Binding {
        pub active: bool,
    }
}
#[lean(rename = "symbol")]
pub struct Renamed {
    pub ok: bool,
}
pub struct Buf<T, const N: usize> {
    pub data: [T; N],
}
"#;

#[test]
fn cross_ingot_lean_consumer_generic_qualified_and_renamed() {
    let tmp = tempdir().unwrap();
    let (db, url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("def_pkg", LEAN_MODEL_DEF_SRC, &[]),
            (
                "consumer",
                lean_generic_consumer_src(),
                &[("def_pkg", "../def_pkg")],
            ),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db, &url);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    let art = produce_ingot_const(&db, &url, "LEAN_OUT").expect("LEAN_OUT");
    let lean = std::str::from_utf8(&art.bytes).unwrap();
    let expected = "\
structure fe_def_5Fpkg.fe_alpha.fe_Binding where
  fe_count : UInt32

structure fe_def_5Fpkg.fe_beta.fe_Binding where
  fe_active : Bool

structure fe_def_5Fpkg.fe_symbol where
  fe_ok : Bool

structure fe_def_5Fpkg.fe_Buf (fe_T : Type) (fe_N : Nat) where
  fe_data : List fe_T
";
    assert_eq!(lean, expected);

    // Cross-ingot Lean consumer refuses an enum containing a hidden-payload record variant.
    let tmp_hid = tempdir().unwrap();
    let hid_def = "pub enum HiddenEnum {\n    Ok,\n    SecretPayload { secret: u32 },\n}\n";
    let hid_consumer = r#"
use core::meta::{DiagSite, fail}
use core::reflect::{Reflect, variant, variant_all_fields_visible, variant_count}
use def_pkg::HiddenEnum
pub const LEAN_OUT: (usize, [u8; 64]) uses (Reflect) = {
    for i in 0 .. variant_count(HiddenEnum) {
        let v = variant(HiddenEnum, i)
        if !variant_all_fields_visible(v) {
            fail(DiagSite::Variant(v), "incomplete variant payload")
        }
    }
    (0, [0; 64])
}
"#;
    let (db_h, url_h) = setup_multi_ingot(
        tmp_hid.path(),
        Target::Evm,
        &[
            ("def_pkg", hid_def, &[]),
            ("consumer", hid_consumer, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let err = produce_ingot_const(&db_h, &url_h, "LEAN_OUT").unwrap_err();
    assert!(err.contains("incomplete variant payload"), "got:\n{err}");
}

#[test]
fn gate2_delta_shadowing_pending_imports_enum_const_formals_and_top_mod_attr() {
    // 1. Private definition must NOT shadow a public glob import for an external caller,
    //    and multiple glob routes to the same target must keep the more visible import.
    let tmp1 = tempdir().unwrap();
    let def1 = r#"
pub mod source {
    pub struct Binding {}
    pub struct Shared {}
}
pub mod api {
    pub struct Anchor {}
    struct Binding {}
    pub use super::source::*
    use super::source::*
}
"#;
    let con1 = r#"
use core::assert
use core::meta::{ident_eq, ident_of}
use core::reflect::{
    DeclVisibility, ModuleEntryKind, Reflect,
    decl_eq, decl_of, module_entry_count, module_entry_decl, module_entry_kind,
    module_entry_name, module_entry_visibility, type_module,
}
use def_pkg::{api, source}

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let m = type_module(api::Anchor)
    var saw_binding: usize = 0
    var saw_shared: usize = 0
    for i in 0 .. module_entry_count(m) {
        let name = module_entry_name(m, i)
        if ident_eq(name, ident_of("Binding")) {
            saw_binding += 1
            assert(module_entry_kind(m, i) == ModuleEntryKind::ReExport)
            assert(decl_eq(module_entry_decl(m, i), decl_of(source::Binding)))
            assert(module_entry_visibility(m, i) == DeclVisibility::Public)
        } else if ident_eq(name, ident_of("Shared")) {
            saw_shared += 1
            assert(module_entry_visibility(m, i) == DeclVisibility::Public)
        }
    }
    assert(saw_binding == 1)
    assert(saw_shared == 1)
    (1, [1, 0, 0, 0])
}
"#;
    let (db1, url1) = setup_multi_ingot(
        tmp1.path(),
        Target::Evm,
        &[
            ("def_pkg", def1, &[]),
            ("consumer", con1, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let (diags1, text1) = check_ingot_diags(&db1, &url1);
    assert!(diags1.is_empty(), "unexpected diagnostics:\n{text1}");
    assert_eq!(produce_ingot_const(&db1, &url1, "OUT").unwrap().bytes, &[1]);

    // 2. Pending generated module reached through a glob import blocks module view inspection.
    let tmp2 = tempdir().unwrap();
    let pend_glob = r#"
use core::meta::{Code, Generate, Item}
use core::reflect::{Reflect, module_entry_count, type_module}

pub mod api {
    pub struct Anchor {}
    pub use super::generated::*
}

pub struct Inspector {}
impl Generate for Inspector {
    fn generate() -> Code<Item> uses (Reflect) {
        let m = type_module(api::Anchor)
        let _ = module_entry_count(m)
        quote { pub struct Done {} }
    }
}

pub mod generated with (Inspector)
"#;
    let (db2, url2) = setup_multi_ingot(tmp2.path(), Target::Evm, &[("pg", pend_glob, &[])], "pg");
    let (diags2, text2) = check_ingot_diags(&db2, &url2);
    assert!(
        !diags2.is_empty()
            && (text2.contains("pending imported")
                || text2.contains("unsettled import or path through pending module")),
        "expected pending imported module error, got:\n{text2}"
    );

    // 2b. Pending generated module reached through a named import alongside a clean anchor
    //     directly hits `cannot inspect module with pending imported members`.
    let tmp2b = tempdir().unwrap();
    let pend_named = r#"
use core::meta::{Code, Generate, Item}
use core::reflect::{Reflect, module_entry_count, type_module}

pub mod api {
    pub struct Anchor {}
    pub use super::generated::Missing
}

pub struct Inspector {}
impl Generate for Inspector {
    fn generate() -> Code<Item> uses (Reflect) {
        let m = type_module(api::Anchor)
        let _ = module_entry_count(m)
        quote { pub struct Missing {} }
    }
}

pub mod generated with (Inspector)
"#;
    let (db2b, url2b) =
        setup_multi_ingot(tmp2b.path(), Target::Evm, &[("pn", pend_named, &[])], "pn");
    let (diags2b, text2b) = check_ingot_diags(&db2b, &url2b);
    assert!(
        !diags2b.is_empty()
            && (text2b.contains("pending imported")
                || text2b.contains("unsettled import or path through pending module")),
        "expected pending imported module error for named import, got:\n{text2b}"
    );

    // 3. Closed enum const arg reports Value; negative signed const is rejected by unsigned projections;
    //    exact Wasm u32::MAX fits usize while u32::MAX + 1 overflows.
    let tmp3 = tempdir().unwrap();
    let def3 = r#"
pub enum Color { Red, Blue }
pub const NEG_ONE: i64 = -1
pub struct ColorBox<const C: Color> {}
pub struct SignedBox<const S: i64> {}
pub struct BigU<const N: u256> {}
"#;
    let con3 = r#"
use core::assert
use core::reflect::{
    ConstArgStatus, Reflect, app_const_arg, const_arg_as_usize, const_arg_fits_usize,
    const_arg_status,
}
use def_pkg::{BigU, Color, ColorBox, NEG_ONE, SignedBox}

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let c = app_const_arg(ColorBox<Color::Red>, 0)
    assert(const_arg_status(c) == ConstArgStatus::Value)

    let neg = app_const_arg(SignedBox<NEG_ONE>, 0)
    assert(const_arg_status(neg) == ConstArgStatus::Value)
    assert(!const_arg_fits_usize(neg))

    let max32 = app_const_arg(BigU<4294967295>, 0)
    assert(const_arg_fits_usize(max32))
    assert(const_arg_as_usize(max32) == 4294967295)

    let over32 = app_const_arg(BigU<4294967296>, 0)
    assert(!const_arg_fits_usize(over32))
    (1, [1, 0, 0, 0])
}
"#;
    let (db3, url3) = setup_multi_ingot(
        tmp3.path(),
        Target::Wasm,
        &[
            ("def_pkg", def3, &[]),
            ("consumer", con3, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let (diags3, text3) = check_ingot_diags(&db3, &url3);
    assert!(diags3.is_empty(), "unexpected diagnostics:\n{text3}");
    assert_eq!(produce_ingot_const(&db3, &url3, "OUT").unwrap().bytes, &[1]);

    // 4. Func, Trait, and TypeAlias formals support type_kind and type_eq consistently.
    let tmp4 = tempdir().unwrap();
    let def4 = r#"
pub struct Anchor {}
pub fn identity<T>(_ x: T) -> T { x }
pub trait HasVal<A> {}
pub type PairAlias<X> = (X, X)
"#;
    let con4 = r#"
use core::assert
use core::meta::{ident_eq, ident_of}
use core::reflect::{
    KindTag, Reflect, decl_generic_param_ty, kind_tag, module_entry_count,
    module_entry_decl, module_entry_name, type_eq, type_kind, type_module,
}
use def_pkg::Anchor

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let m = type_module(Anchor)
    var checked: usize = 0
    for i in 0 .. module_entry_count(m) {
        let name = module_entry_name(m, i)
        if ident_eq(name, ident_of("identity"))
            || ident_eq(name, ident_of("HasVal"))
            || ident_eq(name, ident_of("PairAlias"))
        {
            let p = decl_generic_param_ty(module_entry_decl(m, i), 0)
            assert(kind_tag(type_kind(p)) == KindTag::Star)
            assert(type_eq(p, p))
            checked += 1
        }
    }
    assert(checked == 3)
    (1, [1, 0, 0, 0])
}
"#;
    let (db4, url4) = setup_multi_ingot(
        tmp4.path(),
        Target::Evm,
        &[
            ("def_pkg", def4, &[]),
            ("consumer", con4, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let (diags4, text4) = check_ingot_diags(&db4, &url4);
    assert!(diags4.is_empty(), "unexpected diagnostics:\n{text4}");
    assert_eq!(produce_ingot_const(&db4, &url4, "OUT").unwrap().bytes, &[1]);

    // Calling size_of on a Func formal fails closed consistently as opaque type parameter.
    let tmp4_err = tempdir().unwrap();
    let con4_err = r#"
use core::meta::{ident_eq, ident_of}
use core::reflect::{
    Reflect, decl_generic_param_ty, module_entry_count, module_entry_decl,
    module_entry_name, size_of, type_module,
}
use def_pkg::Anchor

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let m = type_module(Anchor)
    for i in 0 .. module_entry_count(m) {
        if ident_eq(module_entry_name(m, i), ident_of("identity")) {
            let p = decl_generic_param_ty(module_entry_decl(m, i), 0)
            let _ = size_of(p)
        }
    }
    (1, [1, 0, 0, 0])
}
"#;
    let (db4e, url4e) = setup_multi_ingot(
        tmp4_err.path(),
        Target::Evm,
        &[
            ("def_pkg", def4, &[]),
            ("consumer", con4_err, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let err4 = produce_ingot_const(&db4e, &url4e, "OUT").unwrap_err();
    assert!(
        err4.contains("opaque type parameter"),
        "expected opaque type parameter error on Func formal size_of, got:\n{err4}"
    );

    // 5. Top-level inner attribute arg site anchors at the actual `#![...]` argument.
    let tmp5 = tempdir().unwrap();
    let def5 = "#![lean(rename = \"a\", rename = \"b\")]\npub struct Anchor {}\n";
    let con5 = r#"
use core::meta::{DiagSite, fail, ident_eq, ident_of}
use core::reflect::{
    Reflect, attr_arg_count, attr_arg_key_segment, attr_arg_site, attr_path_segment,
    decl_attr, decl_attr_count, decl_of, module_decl, type_module,
}
use def_pkg::Anchor

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let md = module_decl(type_module(Anchor))
    for i in 0 .. decl_attr_count(md) {
        let a = decl_attr(md, i)
        if ident_eq(attr_path_segment(a, 0), ident_of("lean")) {
            var seen: bool = false
            for j in 0 .. attr_arg_count(a) {
                if ident_eq(attr_arg_key_segment(a, j, 0), ident_of("rename")) {
                    if seen {
                        fail(DiagSite::Site(attr_arg_site(a, j)), "dup top mod rename")
                    }
                    seen = true
                }
            }
        }
    }
    (1, [1, 0, 0, 0])
}
"#;
    let (db5, url5) = setup_multi_ingot(
        tmp5.path(),
        Target::Evm,
        &[
            ("def_pkg", def5, &[]),
            ("consumer", con5, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let err5 = produce_ingot_const(&db5, &url5, "OUT").unwrap_err();
    assert!(err5.contains("dup top mod rename"), "got:\n{err5}");
    assert!(
        err5.contains("rename = \"b\""),
        "expected top-level #![...] anchor at second rename arg, got:\n{err5}"
    );

    // 6. Same-module reflection excludes synthetic prelude imports while keeping explicit
    //    imports of prelude targets, prefers local Def over Named import, and keeps the
    //    most-visible glob route when both routes are visible to the caller.
    let tmp6 = tempdir().unwrap();
    let src6 = r#"
use core::assert
use core::meta::{ident_eq, ident_of}
use core::option::Option
use core::reflect::{
    DeclVisibility, ModuleEntryKind, Reflect,
    decl_eq, decl_of, module_entry_count, module_entry_decl, module_entry_kind,
    module_entry_name, module_entry_visibility, type_module,
}

pub mod source {
    pub struct Shared {}
}
pub mod s1 {
    pub struct Clash {}
}
pub mod s2 {
    pub struct Clash {}
}
pub mod other {
    pub struct Local {}
}
pub struct Anchor {}
pub struct Local {}
pub use other::Local as Local
use source::*
pub use source::*
pub use s1::*
pub use s2::*

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let m = type_module(Anchor)
    var saw_option: usize = 0
    var saw_result: usize = 0
    var saw_local: usize = 0
    var saw_shared: usize = 0
    var saw_clash: usize = 0
    for i in 0 .. module_entry_count(m) {
        let name = module_entry_name(m, i)
        if ident_eq(name, ident_of("Option")) {
            saw_option += 1
            assert(module_entry_kind(m, i) == ModuleEntryKind::ReExport)
        } else if ident_eq(name, ident_of("Result")) {
            saw_result += 1
        } else if ident_eq(name, ident_of("Local")) {
            saw_local += 1
            assert(module_entry_kind(m, i) == ModuleEntryKind::Definition)
            assert(decl_eq(module_entry_decl(m, i), decl_of(Local)))
        } else if ident_eq(name, ident_of("Shared")) {
            saw_shared += 1
            assert(module_entry_visibility(m, i) == DeclVisibility::Public)
        } else if ident_eq(name, ident_of("Clash")) {
            saw_clash += 1
            assert(module_entry_visibility(m, i) == DeclVisibility::Public)
        }
    }
    assert(saw_option == 1)
    assert(saw_result == 0)
    assert(saw_local == 1)
    assert(saw_shared == 1)
    assert(saw_clash == 2)
    (1, [1, 0, 0, 0])
}
"#;
    let (db6, url6) = setup_multi_ingot(tmp6.path(), Target::Evm, &[("same", src6, &[])], "same");
    let (diags6, text6) = check_ingot_diags(&db6, &url6);
    assert!(diags6.is_empty(), "unexpected diagnostics:\n{text6}");
    assert_eq!(produce_ingot_const(&db6, &url6, "OUT").unwrap().bytes, &[1]);

    // 7. Negative signed const is rejected by const_arg_as_u256 as well.
    let tmp7 = tempdir().unwrap();
    let con7 = r#"
use core::reflect::{Reflect, app_const_arg, const_arg_as_u256}
use def_pkg::{NEG_ONE, SignedBox}
pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    let _ = const_arg_as_u256(app_const_arg(SignedBox<NEG_ONE>, 0))
    (1, [1, 0, 0, 0])
}
"#;
    let (db7, url7) = setup_multi_ingot(
        tmp7.path(),
        Target::Evm,
        &[
            ("def_pkg", def3, &[]),
            ("consumer", con7, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let err7 = produce_ingot_const(&db7, &url7, "OUT").unwrap_err();
    assert!(
        err7.contains("unsigned integer fitting `u256`"),
        "expected negative u256 rejection, got:\n{err7}"
    );
}

#[test]
#[ignore = "requires local lean 4.35.0 toolchain"]
fn cross_ingot_lean_consumer_checks_with_lean() {
    let version = Command::new("lean")
        .arg("--version")
        .output()
        .expect("lean");
    assert!(version.status.success());
    let ver_str = String::from_utf8_lossy(&version.stdout);
    assert!(
        ver_str.contains("4.35.0"),
        "expected Lean 4.35.0, got: {ver_str}"
    );

    let tmp = tempdir().unwrap();
    let (db, url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("def_pkg", LEAN_MODEL_DEF_SRC, &[]),
            (
                "consumer",
                lean_generic_consumer_src(),
                &[("def_pkg", "../def_pkg")],
            ),
        ],
        "consumer",
    );
    let art = produce_ingot_const(&db, &url, "LEAN_OUT").expect("LEAN_OUT");
    let lean_path = tmp.path().join("Generated.lean");
    let mut content = String::from_utf8(art.bytes.to_vec()).unwrap();
    content.push_str(
        "\n#check (fe_def_5Fpkg.fe_alpha.fe_Binding.mk (1 : UInt32))\n\
         #check (fe_def_5Fpkg.fe_beta.fe_Binding.mk true)\n\
         #check (fe_def_5Fpkg.fe_symbol.mk false)\n\
         #check (fe_def_5Fpkg.fe_Buf.mk (fe_T := Bool) (fe_N := 2) [true, false])\n",
    );
    fs::write(&lean_path, content).unwrap();
    let out = Command::new("lean")
        .arg(&lean_path)
        .output()
        .expect("run lean");
    assert!(
        out.status.success(),
        "lean failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn field_label_matrix_tuple_structs_generics_wide_and_confinement() {
    let tmp = tempdir().unwrap();
    let def_src = r#"
use core::reflect::{Field, Reflect, field, variant, variant_field}

pub struct Named {
    pub alpha: u32,
    pub beta: u64,
}

pub struct Pair(pub u32, pub u64)
pub struct EmptyTuple()
pub struct EmptyRecord {}

pub struct GenPair<T>(pub T, pub u64)
pub struct GenTriple<A, B>(pub A, pub B, pub u64)

pub struct Sparse(u32, pub u64)

pub struct HiddenNamed {
    secret: u32,
    pub open: bool,
}

struct PrivateOwner(pub u32)

enum PrivateEnum {
    A(u32),
    B { pub x: u32 },
}

pub fn owner_type() -> Type {
    PrivateOwner
}

pub fn private_enum_variant() -> core::reflect::Variant uses (Reflect) {
    variant(PrivateEnum, 0)
}

pub enum Payload {
    Tup(u32, u64),
    Rec {
        pub first: u32,
        pub second: u64,
    },
    Mixed {
        hidden: u32,
        pub shown: u64,
    },
}

pub struct WideTuple20(
    pub u8, pub u16, pub u32, pub u64, pub u128,
    pub u8, pub u16, pub u32, pub u64, pub u128,
    pub u8, pub u16, pub u32, pub u64, pub u128,
    pub u8, pub u16, pub u32, pub u64, pub u256,
)

pub struct WideNamed20 {
    pub f0: u8, pub f1: u8, pub f2: u8, pub f3: u8, pub f4: u8,
    pub f5: u8, pub f6: u8, pub f7: u8, pub f8: u8, pub f9: u8,
    pub f10: u8, pub f11: u8, pub f12: u8, pub f13: u8, pub f14: u8,
    pub f15: u8, pub f16: u8, pub f17: u8, pub f18: u8, pub f19: u8,
}

pub fn priv_tuple_field() -> Field uses (Reflect) {
    field(Sparse, 0)
}

pub fn priv_named_field() -> Field uses (Reflect) {
    field(HiddenNamed, 0)
}

pub fn priv_owner_field() -> Field uses (Reflect) {
    field(PrivateOwner, 0)
}

pub fn priv_variant_field() -> Field uses (Reflect) {
    variant_field(variant(Payload, 2), 0)
}

pub fn sum_pair(_ p: Pair) -> u64 {
    (p.0 as u64) + p.1
}
"#;

    let consumer_src = r#"
use core::assert
use core::meta::{ident_eq, ident_of}
use core::reflect::{
    FieldLabel, Reflect,
    all_fields_visible, decl_of, decl_open_type, describe,
    field, field_count, field_index, field_is_named, field_label, field_name, field_ty,
    type_eq, variant, variant_all_fields_visible, variant_field, variant_field_count,
}
use def_pkg::{
    EmptyRecord, EmptyTuple, GenPair, GenTriple, HiddenNamed, Named, Pair, Payload, Sparse,
    WideNamed20, WideTuple20, sum_pair,
}

fn check_empty_fixed_name(_ name: String<31>) -> bool {
    let bytes = name.as_bytes().to_array()
    var i: usize = 0
    while i < 31 {
        if bytes[i] != 0 {
            return false
        }
        i += 1
    }
    true
}

pub fn runtime_uses_pair() -> u64 {
    let p = Pair(10, 32)
    sum_pair(p) + (p.0 as u64)
}

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    // 1. Named struct
    assert(field_count(Named) == 2)
    let n0 = field(Named, 0)
    let n1 = field(Named, 1)
    assert(field_is_named(n0) && field_is_named(n1))
    assert(ident_eq(field_name(n0), ident_of("alpha")))
    assert(ident_eq(field_name(n1), ident_of("beta")))
    match field_label(n0) {
        FieldLabel::Named(id) => assert(ident_eq(id, ident_of("alpha"))),
        FieldLabel::Positional(_) => assert(false),
    }
    match field_label(n1) {
        FieldLabel::Named(id) => assert(ident_eq(id, ident_of("beta"))),
        FieldLabel::Positional(_) => assert(false),
    }
    assert(field_index(n0) == 0 && field_index(n1) == 1)

    // 2. Structural tuple
    assert(field_count((u32, u64)) == 2)
    let t0 = field((u32, u64), 0)
    let t1 = field((u32, u64), 1)
    assert(!field_is_named(t0) && !field_is_named(t1))
    match field_label(t0) {
        FieldLabel::Named(_) => assert(false),
        FieldLabel::Positional(pos) => assert(pos == 0),
    }
    match field_label(t1) {
        FieldLabel::Named(_) => assert(false),
        FieldLabel::Positional(pos) => assert(pos == 1),
    }
    let dt = describe((u32, u64))
    assert(dt.field_count == 2)
    assert(check_empty_fixed_name(dt.fields[0].name))
    assert(check_empty_fixed_name(dt.fields[1].name))

    // 3. Tuple struct (Pair, empty tuple struct, empty record struct)
    assert(field_count(Pair) == 2)
    assert(all_fields_visible(Pair))
    let p0 = field(Pair, 0)
    let p1 = field(Pair, 1)
    assert(!field_is_named(p0) && !field_is_named(p1))
    assert(field_index(p0) == 0 && field_index(p1) == 1)
    assert(type_eq(field_ty(p0), u32) && type_eq(field_ty(p1), u64))
    match field_label(p0) {
        FieldLabel::Named(_) => assert(false),
        FieldLabel::Positional(pos) => assert(pos == 0),
    }
    match field_label(p1) {
        FieldLabel::Named(_) => assert(false),
        FieldLabel::Positional(pos) => assert(pos == 1),
    }
    let dp = describe(Pair)
    assert(dp.field_count == 2)
    assert(check_empty_fixed_name(dp.fields[0].name))
    assert(check_empty_fixed_name(dp.fields[1].name))

    assert(field_count(EmptyTuple) == 0)
    assert(field_count(EmptyRecord) == 0)

    // 4. Enum payload styles (tuple, record, mixed visibility record)
    let vt = variant(Payload, 0)
    assert(variant_field_count(vt) == 2)
    let vt0 = variant_field(vt, 0)
    let vt1 = variant_field(vt, 1)
    assert(!field_is_named(vt0) && !field_is_named(vt1))
    match field_label(vt0) {
        FieldLabel::Named(_) => assert(false),
        FieldLabel::Positional(pos) => assert(pos == 0),
    }
    match field_label(vt1) {
        FieldLabel::Named(_) => assert(false),
        FieldLabel::Positional(pos) => assert(pos == 1),
    }

    let vr = variant(Payload, 1)
    assert(variant_field_count(vr) == 2)
    let vr0 = variant_field(vr, 0)
    let vr1 = variant_field(vr, 1)
    assert(field_is_named(vr0) && field_is_named(vr1))
    match field_label(vr0) {
        FieldLabel::Named(id) => assert(ident_eq(id, ident_of("first"))),
        FieldLabel::Positional(_) => assert(false),
    }
    match field_label(vr1) {
        FieldLabel::Named(id) => assert(ident_eq(id, ident_of("second"))),
        FieldLabel::Positional(_) => assert(false),
    }

    let vm = variant(Payload, 2)
    assert(variant_field_count(vm) == 1)
    assert(!variant_all_fields_visible(vm))
    let vm0 = variant_field(vm, 0)
    assert(field_index(vm0) == 1)
    match field_label(vm0) {
        FieldLabel::Named(id) => assert(ident_eq(id, ident_of("shown"))),
        FieldLabel::Positional(_) => assert(false),
    }

    // 5. Partial visibility preserves original declaration index
    assert(field_count(Sparse) == 1)
    assert(!all_fields_visible(Sparse))
    let s0 = field(Sparse, 0)
    assert(!field_is_named(s0))
    assert(field_index(s0) == 1)
    assert(type_eq(field_ty(s0), u64))
    match field_label(s0) {
        FieldLabel::Named(_) => assert(false),
        FieldLabel::Positional(pos) => assert(pos == 1),
    }

    assert(field_count(HiddenNamed) == 1)
    assert(!all_fields_visible(HiddenNamed))
    let h0 = field(HiddenNamed, 0)
    assert(field_index(h0) == 1)
    match field_label(h0) {
        FieldLabel::Named(id) => assert(ident_eq(id, ident_of("open"))),
        FieldLabel::Positional(_) => assert(false),
    }

    // 6. Generic tuple structs without describe or layout
    assert(field_count(GenPair) == 2)
    let gp0 = field(GenPair, 0)
    let gp1 = field(GenPair, 1)
    match field_label(gp0) {
        FieldLabel::Named(_) => assert(false),
        FieldLabel::Positional(pos) => assert(pos == 0),
    }
    match field_label(gp1) {
        FieldLabel::Named(_) => assert(false),
        FieldLabel::Positional(pos) => assert(pos == 1),
    }
    assert(type_eq(field_ty(gp1), u64))

    let gp_open = decl_open_type(decl_of(GenPair))
    assert(field_count(gp_open) == 2)
    match field_label(field(gp_open, 0)) {
        FieldLabel::Named(_) => assert(false),
        FieldLabel::Positional(pos) => assert(pos == 0),
    }
    assert(type_eq(field_ty(field(gp_open, 1)), u64))

    let gt_open = decl_open_type(decl_of(GenTriple))
    assert(field_count(gt_open) == 3)
    match field_label(field(gt_open, 2)) {
        FieldLabel::Named(_) => assert(false),
        FieldLabel::Positional(pos) => assert(pos == 2),
    }
    assert(type_eq(field_ty(field(gt_open, 2)), u64))

    // 7. Wide products (20 fields, exceeding MAX_FIELDS = 16) without describe/layout
    assert(field_count(WideTuple20) == 20)
    var i: usize = 0
    while i < 20 {
        let wf = field(WideTuple20, i)
        match field_label(wf) {
            FieldLabel::Named(_) => assert(false),
            FieldLabel::Positional(pos) => assert(pos == i),
        }
        i += 1
    }
    assert(type_eq(field_ty(field(WideTuple20, 19)), u256))

    assert(field_count(WideNamed20) == 20)
    var j: usize = 0
    while j < 20 {
        let nf = field(WideNamed20, j)
        match field_label(nf) {
            FieldLabel::Named(_) => assert(true),
            FieldLabel::Positional(_) => assert(false),
        }
        assert(field_index(nf) == j)
        assert(type_eq(field_ty(nf), u8))
        j += 1
    }

    (1, [1, 0, 0, 0])
}
"#;

    let (db, url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("def_pkg", def_src, &[]),
            ("consumer", consumer_src, &[("def_pkg", "../def_pkg")]),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db, &url);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    assert_eq!(produce_ingot_const(&db, &url, "OUT").unwrap().bytes, &[1]);

    // field_name rejects positional fields across tuple structs, tuples, and tuple variants.
    for (label, expr) in [
        ("tuple_struct", "field_name(field(Pair, 0))"),
        ("structural_tuple", "field_name(field((u32, u64), 0))"),
        (
            "tuple_variant",
            "field_name(variant_field(variant(Payload, 0), 0))",
        ),
    ] {
        let t = tempdir().unwrap();
        let con = format!(
            r#"
use core::reflect::{{Reflect, field, field_name, variant, variant_field}}
use def_pkg::{{Pair, Payload}}
pub const BAD: (usize, [u8; 4]) uses (Reflect) = {{
    let _ = {expr}
    (1, [1, 0, 0, 0])
}}
"#
        );
        let (db_bad, url_bad) = setup_multi_ingot(
            t.path(),
            Target::Evm,
            &[
                ("def_pkg", def_src, &[]),
                ("consumer", &con, &[("def_pkg", "../def_pkg")]),
            ],
            "consumer",
        );
        let err = produce_ingot_const(&db_bad, &url_bad, "BAD").unwrap_err();
        assert!(
            err.contains("unnamed field has no identifier name"),
            "{label}: expected unnamed field error, got:\n{err}"
        );
    }

    // Cross-ingot confinement: every Field accessor rejects leaked inaccessible handles.
    for helper in [
        "priv_tuple_field",
        "priv_named_field",
        "priv_owner_field",
        "priv_variant_field",
    ] {
        for accessor in [
            "field_label(h)",
            "field_is_named(h)",
            "field_name(h)",
            "field_index(h)",
            "field_ty(h)",
            "field_attr_count(h)",
        ] {
            let t = tempdir().unwrap();
            let con = format!(
                r#"
use core::reflect::{{
    Reflect, field_attr_count, field_index, field_is_named, field_label, field_name, field_ty,
}}
use def_pkg::{helper}
pub const BAD: (usize, [u8; 4]) uses (Reflect) = {{
    let h = {helper}()
    let _ = {accessor}
    (1, [1, 0, 0, 0])
}}
"#
            );
            let (db_bad, url_bad) = setup_multi_ingot(
                t.path(),
                Target::Evm,
                &[
                    ("def_pkg", def_src, &[]),
                    ("consumer", &con, &[("def_pkg", "../def_pkg")]),
                ],
                "consumer",
            );
            let err = produce_ingot_const(&db_bad, &url_bad, "BAD").unwrap_err();
            assert!(
                err.contains("cannot inspect inaccessible field"),
                "{helper}/{accessor}: expected inaccessible field error, got:\n{err}"
            );
        }
    }

    // Cross-ingot confinement: returned private owner Type and Variant fail closed
    // consistently with Field handles (no type-vs-handle inconsistency).
    for accessor in [
        "field_count(t)",
        "field(t, 0)",
        "field_type(t, 0)",
        "describe(t)",
        "all_fields_visible(t)",
    ] {
        let t = tempdir().unwrap();
        let con = format!(
            r#"
use core::reflect::{{Reflect, all_fields_visible, describe, field, field_count, field_type}}
use def_pkg::owner_type
pub const BAD: (usize, [u8; 4]) uses (Reflect) = {{
    let t = owner_type()
    let _ = {accessor}
    (1, [1, 0, 0, 0])
}}
"#
        );
        let (db_bad, url_bad) = setup_multi_ingot(
            t.path(),
            Target::Evm,
            &[
                ("def_pkg", def_src, &[]),
                ("consumer", &con, &[("def_pkg", "../def_pkg")]),
            ],
            "consumer",
        );
        let err = produce_ingot_const(&db_bad, &url_bad, "BAD").unwrap_err();
        assert!(
            err.contains("cannot inspect inaccessible field"),
            "owner_type/{accessor}: expected inaccessible field error, got:\n{err}"
        );
    }
    for accessor in [
        "variant_field_count(v)",
        "variant_field(v, 0)",
        "variant_all_fields_visible(v)",
    ] {
        let t = tempdir().unwrap();
        let con = format!(
            r#"
use core::reflect::{{Reflect, variant_all_fields_visible, variant_field, variant_field_count}}
use def_pkg::private_enum_variant
pub const BAD: (usize, [u8; 4]) uses (Reflect) = {{
    let v = private_enum_variant()
    let _ = {accessor}
    (1, [1, 0, 0, 0])
}}
"#
        );
        let (db_bad, url_bad) = setup_multi_ingot(
            t.path(),
            Target::Evm,
            &[
                ("def_pkg", def_src, &[]),
                ("consumer", &con, &[("def_pkg", "../def_pkg")]),
            ],
            "consumer",
        );
        let err = produce_ingot_const(&db_bad, &url_bad, "BAD").unwrap_err();
        assert!(
            err.contains("cannot inspect inaccessible field"),
            "private_enum_variant/{accessor}: expected inaccessible field error, got:\n{err}"
        );
    }

    // Cross-ingot Derive delegation on private tuple struct and generic tuple struct.
    let tmp_drv = tempdir().unwrap();
    let derive_pkg = r#"
use core::assert
use core::derive::Derive
use core::meta::{Code, Item}
use core::reflect::{FieldLabel, Reflect, field, field_count, field_label}

pub trait PosCount {
    const POS_COUNT: usize
}

pub struct PosCounter {}

impl Derive<trait PosCount> for PosCounter {
    fn derive(_ subject: Type) -> Code<Item> uses (Reflect) {
        let n = field_count(subject)
        var pos_count: usize = 0
        var i: usize = 0
        while i < n {
            match field_label(field(subject, i)) {
                FieldLabel::Named(_) => assert(false),
                FieldLabel::Positional(pos) => {
                    assert(pos == i)
                    pos_count += 1
                },
            }
            i += 1
        }
        quote {
            const POS_COUNT: usize = ${pos_count}
        }
    }
}
"#;
    let owner_pkg = r#"
use derive_pkg::{PosCount, PosCounter}

struct PrivPair(u32, u64)
impl PosCount for PrivPair with (PosCounter)

pub struct GenPair<T>(pub T, pub u64)
impl<T> PosCount for GenPair<T> with (PosCounter)

pub const CHECK: (usize, [u8; 4]) = {
    let a: u8 = <PrivPair as PosCount>::POS_COUNT.downcast_truncate()
    let b: u8 = <GenPair<bool> as PosCount>::POS_COUNT.downcast_truncate()
    (2, [a, b, 0, 0])
}
"#;
    let (db_d, url_d) = setup_multi_ingot(
        tmp_drv.path(),
        Target::Evm,
        &[
            ("derive_pkg", derive_pkg, &[]),
            ("owner_pkg", owner_pkg, &[("derive_pkg", "../derive_pkg")]),
        ],
        "owner_pkg",
    );
    let (diags_d, text_d) = check_ingot_diags(&db_d, &url_d);
    assert!(diags_d.is_empty(), "derive diagnostics:\n{text_d}");
    assert_eq!(
        produce_ingot_const(&db_d, &url_d, "CHECK").unwrap().bytes,
        &[2, 2]
    );

    // Colour-free CT ADT confinement: FieldLabel is rejected at runtime boundaries (3-0099).
    let tmp_rt = tempdir().unwrap();
    let rt_src = r#"
use core::reflect::FieldLabel

contract BadContract {
    label: FieldLabel,
    init(_ p: FieldLabel) {}
}
"#;
    let (db_rt, url_rt) = setup_multi_ingot(
        tmp_rt.path(),
        Target::Evm,
        &[("rt_bad", rt_src, &[])],
        "rt_bad",
    );
    let (_, rt_text) = check_ingot_full_diags(&db_rt, &url_rt);
    assert!(
        rt_text.contains("error[3-0099]") && rt_text.contains("FieldLabel"),
        "expected error[3-0099] for FieldLabel at runtime boundary, got:\n{rt_text}"
    );
}

#[test]
fn open_type_param_blocks_then_resolves_while_decl_formal_stays_opaque() {
    let tmp = tempdir().unwrap();
    let src = r#"
use core::assert
use core::reflect::{
    KindTag, Reflect,
    app_arg, array_elem, decl_generic_param_ty, decl_of, field_type, kind_tag,
    module_entry_count, module_entry_decl, module_entry_name, owner_module, type_eq, type_kind,
}
use core::meta::{ident_eq, ident_of}

pub struct Anchor {}
pub struct Boxed<T> {
    pub value: T,
}
pub type PairAlias<X> = (X, X)
pub struct Defaulted<X, Y = u32>(pub X, pub Y)
pub fn is_u256<T>() -> bool uses (Reflect) {
    type_eq(T, u256)
}
pub fn generic_fn<T>(_ x: T) -> T {
    x
}

pub fn mixed_check<U>() -> bool uses (Reflect) {
    let t = decl_generic_param_ty(find_decl("generic_fn"), 0)
    let pair: Type = (t, U)
    type_eq(pair, (t, u256))
}

pub fn alias_and_default_in_generic<U>() -> bool uses (Reflect) {
    let t = decl_generic_param_ty(find_decl("generic_fn"), 0)
    let a: Type = PairAlias<t>
    let b: Type = Defaulted<t>
    type_eq(field_type(a, 0), t) && type_eq(app_arg(b, 0), t) && type_eq(U, U)
}

fn find_decl(_ name: String<16>) -> core::reflect::Decl uses (Reflect) {
    let m = owner_module(decl_of(Anchor))
    let count = module_entry_count(m)
    var i: usize = 0
    while i < count {
        if ident_eq(module_entry_name(m, i), ident_of("generic_fn")) {
            return module_entry_decl(m, i)
        }
        i += 1
    }
    assert(false)
    decl_of(Anchor)
}

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    assert(is_u256<u256>())
    assert(!is_u256<u32>())

    let box_t = decl_generic_param_ty(decl_of(Boxed), 0)
    assert(type_eq(box_t, box_t))
    assert(!type_eq(box_t, u256))
    assert(kind_tag(type_kind(box_t)) == KindTag::Star)

    let fn_t = decl_generic_param_ty(find_decl("generic_fn"), 0)
    assert(type_eq(fn_t, fn_t))
    assert(!type_eq(fn_t, u256))
    assert(!type_eq(fn_t, box_t))
    assert(kind_tag(type_kind(fn_t)) == KindTag::Star)

    // Construction preserves declaration-formal provenance through projections.
    let arr_t: Type = [fn_t; 4]
    assert(type_eq(array_elem(arr_t), fn_t))
    let tup_t: Type = (fn_t, u32)
    assert(type_eq(field_type(tup_t, 0), fn_t))
    let wrap_t: Type = Boxed<fn_t>
    assert(type_eq(app_arg(wrap_t, 0), fn_t))
    let alias_t: Type = PairAlias<fn_t>
    assert(type_eq(field_type(alias_t, 0), fn_t))
    let def_t: Type = Defaulted<fn_t>
    assert(type_eq(app_arg(def_t, 0), fn_t))
    assert(type_eq(app_arg(def_t, 1), u32))

    // Shared DAG tuple construction must stay linear (not exponential in depth).
    var shared: Type = fn_t
    var depth: usize = 0
    while depth < 30 {
        shared = (shared, shared)
        depth += 1
    }
    var cur: Type = shared
    var down: usize = 0
    while down < 30 {
        assert(type_eq(field_type(cur, 0), field_type(cur, 1)))
        cur = field_type(cur, 0)
        down += 1
    }
    assert(type_eq(cur, fn_t))

    // Mixed formal + ambient open parameter never grants formal status to U.
    assert(mixed_check<u256>())
    assert(!mixed_check<u32>())
    assert(alias_and_default_in_generic<bool>())
    (1, [1, 0, 0, 0])
}
"#;
    let (db, url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[("open_test", src, &[])],
        "open_test",
    );
    let (diags, text) = check_ingot_diags(&db, &url);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    assert_eq!(produce_ingot_const(&db, &url, "OUT").unwrap().bytes, &[1]);

    // Opaque shape and layout restrictions stay rejected on reflected declaration formals.
    for expr in ["size_of(t)", "describe(t)", "field_count(t)"] {
        let t = tempdir().unwrap();
        let bad_src = format!(
            r#"
use core::assert
use core::meta::{{ident_eq, ident_of}}
use core::reflect::{{
    Decl, Reflect, decl_generic_param_ty, decl_of, describe, field_count,
    module_entry_count, module_entry_decl, module_entry_name, owner_module, size_of,
}}
pub struct Anchor {{}}
pub fn generic_fn<T>(_ x: T) -> T {{ x }}
fn find_generic() -> Decl uses (Reflect) {{
    let m = owner_module(decl_of(Anchor))
    var i: usize = 0
    while i < module_entry_count(m) {{
        if ident_eq(module_entry_name(m, i), ident_of("generic_fn")) {{
            return module_entry_decl(m, i)
        }}
        i += 1
    }}
    assert(false)
    decl_of(Anchor)
}}
pub const BAD: (usize, [u8; 4]) uses (Reflect) = {{
    let t = decl_generic_param_ty(find_generic(), 0)
    let _ = {expr}
    (1, [1, 0, 0, 0])
}}
"#
        );
        let (db_b, url_b) = setup_multi_ingot(
            t.path(),
            Target::Evm,
            &[("open_bad", &bad_src, &[])],
            "open_bad",
        );
        let err = produce_ingot_const(&db_b, &url_b, "BAD").unwrap_err();
        assert!(
            err.contains("cannot inspect opaque type parameter"),
            "{expr}: expected opaque type parameter rejection, got:\n{err}"
        );
    }
}

#[test]
fn ergonomic_sum_types_folds_and_level_separation() {
    let tmp = tempdir().unwrap();
    let def_src = r#"
#[tag(flag, version = 2, note = "hello")]
pub struct Tagged {
    #[rename = "alpha_out"]
    pub alpha: u32,
    pub beta: u64,
}

#[marker]
pub struct BareMarked {}

pub struct Buf<T, const N: usize> {
    pub len: usize,
    pub head: T,
}

pub struct HkWrap<F: * -> *, A> {
    pub inner: F<A>,
}

pub enum Choice {
    Empty,
    Pos(u32, bool),
    Rec {
        pub x: u32,
        hidden: u64,
    },
}

pub struct Wide20(
    pub u8, pub u16, pub u32, pub u64, pub u128,
    pub u8, pub u16, pub u32, pub u64, pub u128,
    pub u8, pub u16, pub u32, pub u64, pub u128,
    pub u8, pub u16, pub u32, pub u64, pub u256,
)

pub struct Sparse(u32, pub u64)
"#;

    let derive_src = r#"
use core::derive::Derive
use core::meta::{Code, Item, Where, append, empty}
use core::reflect::{Field, FieldLabel, Reflect, TypeShape, field_label, field_ty, fold_fields, type_shape}

pub trait Summary {
    const NAMED: usize
    const POS_SUM: usize
}

pub struct Summarize {}

impl Derive<trait Summary> for Summarize {
    fn requires(_ subject: Type) -> Code<Where> uses (Reflect) {
        if type_shape(subject) != TypeShape::Struct {
            return empty<Where>()
        }
        fold_fields(subject, empty<Where>(), |acc: Code<Where>, f: Field| {
            let ft = field_ty(f)
            append<Where>(acc, quote { where ${ft}: core::marker::Copy })
        })
    }

    fn derive(_ subject: Type) -> Code<Item> uses (Reflect) {
        let named = fold_fields(subject, 0, |acc: own usize, f: Field| {
            match field_label(f) {
                FieldLabel::Named(_) => acc + 1,
                FieldLabel::Positional(_) => acc,
            }
        })
        let pos_sum = fold_fields(subject, 0, |acc: own usize, f: Field| {
            match field_label(f) {
                FieldLabel::Named(_) => acc,
                FieldLabel::Positional(pos) => acc + pos,
            }
        })
        quote {
            const NAMED: usize = ${named}
            const POS_SUM: usize = ${pos_sum}
        }
    }
}
"#;

    let consumer_src = r#"
use core::assert
use core::meta::{ident_eq, ident_of}
use core::option::Option
use core::reflect::{
    Attr, AttrPayload, AttrValue, ConstArgStatus, Field, GenericArg, GenericParam,
    KindShape, KindTag, Reflect, TypeShape, Variant, VariantShape,
    attr_arg_val, attr_payload, attr_val_usize, attr_value_view,
    const_arg_as_usize, const_arg_status, decl_generic_param, decl_of,
    field, field_index, field_label, FieldLabel, fold_decl_generic_params, fold_field_attrs,
    fold_fields, fold_type_args, fold_type_attrs, fold_variant_fields, fold_variants,
    int_bit_width, int_is_pointer_sized, int_is_signed, kind_shape, kind_tag, type_arg, type_eq,
    type_kind, type_shape, variant, variant_shape, decl_open_type,
}
use def_pkg::{BareMarked, Buf, Choice, HkWrap, Sparse, Tagged, Wide20}
use drv_pkg::{Summary, Summarize}

pub struct LocalPair(pub u32, pub u64)
pub struct LocalTagged {
    pub alpha: u32,
    pub beta: u64,
}
impl Summary for LocalPair with (Summarize)
impl Summary for LocalTagged with (Summarize)

// Level-0 types remain valid in ordinary runtime signatures and structs.
pub struct RuntimeShapes {
    pub ts: TypeShape,
    pub vs: VariantShape,
}

pub fn runtime_level0_ok() -> RuntimeShapes {
    RuntimeShapes {
        ts: TypeShape::Struct,
        vs: VariantShape::Tuple,
    }
}

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    // Derived Summary via type_shape + fold_fields + field_label
    assert(<LocalPair as Summary>::NAMED == 0)
    assert(<LocalPair as Summary>::POS_SUM == 1)
    assert(<LocalTagged as Summary>::NAMED == 2)
    assert(<LocalTagged as Summary>::POS_SUM == 0)

    // Sparse hidden first field still reports Positional(1)
    match field_label(field(Sparse, 0)) {
        FieldLabel::Named(_) => assert(false),
        FieldLabel::Positional(pos) => assert(pos == 1),
    }

    // type_shape + independent integer accessors
    assert(type_shape(u32) == TypeShape::Int)
    assert(type_shape((u32, u64)) == TypeShape::Tuple)
    assert(type_shape(Tagged) == TypeShape::Struct)
    assert(type_shape(Choice) == TypeShape::Enum)
    assert(type_shape([u8; 4]) == TypeShape::Array)
    assert(int_bit_width(i32) == 32 && int_is_signed(i32) && !int_is_pointer_sized(i32))

    // VariantShape + fold_variants + fold_variant_fields
    assert(variant_shape(variant(Choice, 0)) == VariantShape::Unit)
    assert(variant_shape(variant(Choice, 1)) == VariantShape::Tuple)
    assert(variant_shape(variant(Choice, 2)) == VariantShape::Record)
    let var_total_fields = fold_variants(Choice, 0, |acc: own usize, v: Variant| {
        acc + fold_variant_fields(v, 0, |facc: own usize, _: Field| facc + 1)
    })
    assert(var_total_fields == 3)

    // KindShape
    match kind_shape(type_kind(Buf)) {
        KindShape::Arrow(p, r) => {
            assert(kind_tag(p) == KindTag::Star)
            match kind_shape(r) {
                KindShape::ConstArrow(ct, res) => {
                    assert(type_eq(ct, usize))
                    assert(kind_tag(res) == KindTag::Star)
                },
                _ => assert(false),
            }
        },
        _ => assert(false),
    }
    match kind_shape(type_kind(HkWrap)) {
        KindShape::Arrow(p, _) => assert(kind_tag(p) == KindTag::Arrow),
        _ => assert(false),
    }

    // GenericArg (applied concrete + open formal) + fold_type_args
    match type_arg(Buf<u32, 4>, 0) {
        GenericArg::Type(ty) => assert(type_eq(ty, u32)),
        GenericArg::Const(_) => assert(false),
    }
    match type_arg(Buf<u32, 4>, 1) {
        GenericArg::Type(_) => assert(false),
        GenericArg::Const(c) => {
            assert(const_arg_status(c) == ConstArgStatus::Value)
            assert(const_arg_as_usize(c) == 4)
        },
    }
    let buf_open = decl_open_type(decl_of(Buf))
    let open_const_count = fold_type_args(buf_open, 0, |acc: own usize, arg: GenericArg| {
        match arg {
            GenericArg::Type(_) => acc,
            GenericArg::Const(c) => {
                assert(const_arg_status(c) == ConstArgStatus::Param)
                acc + 1
            },
        }
    })
    assert(open_const_count == 1)

    // GenericParam + fold_decl_generic_params
    let buf_decl = decl_of(Buf)
    match decl_generic_param(buf_decl, 0) {
        GenericParam::Type(name, _) => assert(ident_eq(name, ident_of("T"))),
        GenericParam::Const(_, _) => assert(false),
    }
    match decl_generic_param(buf_decl, 1) {
        GenericParam::Type(_, _) => assert(false),
        GenericParam::Const(name, c) => {
            assert(ident_eq(name, ident_of("N")))
            assert(const_arg_status(c) == ConstArgStatus::Param)
        },
    }
    let param_count = fold_decl_generic_params(buf_decl, 0, |acc: own usize, _: GenericParam| {
        acc + 1
    })
    assert(param_count == 2)

    // AttrPayload + AttrValue + attr_arg_val + fold_type_attrs + fold_field_attrs
    let t_attrs = fold_type_attrs(Tagged, 0, |acc: own usize, a: Attr| {
        match attr_payload(a) {
            AttrPayload::Call(n) => {
                assert(n == 3)
                assert(attr_arg_val(a, 0).is_none())
                match attr_arg_val(a, 1) {
                    Option::Some(v) => match attr_value_view(v) {
                        AttrValue::Int(iv) => assert(attr_val_usize(iv) == 2),
                        _ => assert(false),
                    },
                    Option::None => assert(false),
                }
                match attr_arg_val(a, 2) {
                    Option::Some(v) => match attr_value_view(v) {
                        AttrValue::Str(_) => {},
                        _ => assert(false),
                    },
                    Option::None => assert(false),
                }
            },
            _ => assert(false),
        }
        acc + 1
    })
    assert(t_attrs == 1)

    let bare_attrs = fold_type_attrs(BareMarked, 0, |acc: own usize, a: Attr| {
        match attr_payload(a) {
            AttrPayload::Bare => acc + 1,
            _ => acc,
        }
    })
    assert(bare_attrs == 1)

    let f_attrs = fold_field_attrs(field(Tagged, 0), 0, |acc: own usize, a: Attr| {
        match attr_payload(a) {
            AttrPayload::Value(v) => match attr_value_view(v) {
                AttrValue::Str(_) => acc + 1,
                _ => acc,
            },
            _ => acc,
        }
    })
    assert(f_attrs == 1)

    // Wide20 fold_fields cost sanity
    let wide_sum = fold_fields(Wide20, 0, |acc: own usize, f: Field| acc + field_index(f))
    assert(wide_sum == 190)

    (1, [1, 0, 0, 0])
}
"#;

    let (db, url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("def_pkg", def_src, &[]),
            ("drv_pkg", derive_src, &[]),
            (
                "consumer",
                consumer_src,
                &[("def_pkg", "../def_pkg"), ("drv_pkg", "../drv_pkg")],
            ),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db, &url);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    assert_eq!(produce_ingot_const(&db, &url, "OUT").unwrap().bytes, &[1]);

    // Compile-time-only sum types are rejected at runtime boundaries (3-0099).
    let tmp_rt = tempdir().unwrap();
    let rt_src = r#"
use core::reflect::{AttrPayload, AttrValue, FieldLabel, GenericArg, GenericParam, KindShape}

contract BadContract {
    a: FieldLabel,
    b: GenericArg,
    c: GenericParam,
    d: KindShape,
    e: AttrPayload,
    f: AttrValue,
}
"#;
    let (db_rt, url_rt) = setup_multi_ingot(
        tmp_rt.path(),
        Target::Evm,
        &[("rt_sum_bad", rt_src, &[])],
        "rt_sum_bad",
    );
    let (_, rt_text) = check_ingot_full_diags(&db_rt, &url_rt);
    for name in [
        "FieldLabel",
        "GenericArg",
        "GenericParam",
        "KindShape",
        "AttrPayload",
        "AttrValue",
    ] {
        assert!(
            rt_text.contains("error[3-0099]") && rt_text.contains(name),
            "expected error[3-0099] mentioning {name}, got:\n{rt_text}"
        );
    }
}

#[test]
fn third_party_reflection_libraries_non_copy_short_circuit_and_full_fidelity() {
    let tmp = tempdir().unwrap();
    let def_src = r#"
pub struct User {
    #[rename = "user_id"]
    pub id: u64,
    pub active: bool,
    pub balance: u256,
}

pub struct Sparse(u32, pub u64)

pub struct LongAndWide {
    pub very_long_field_identifier_exceeding_31_bytes: u8,
    pub f1: u8, pub f2: u8, pub f3: u8, pub f4: u8,
    pub f5: u8, pub f6: u8, pub f7: u8, pub f8: u8, pub f9: u8,
    pub f10: u8, pub f11: u8, pub f12: u8, pub f13: u8, pub f14: u8,
    pub f15: u8, pub f16: u8, pub f17: u8, pub f18: u8, pub f19: u8,
}

pub struct LongOnly {
    pub very_long_field_identifier_exceeding_31_bytes: u8,
}

pub enum WideEnum18 {
    V0, V1, V2, V3, V4, V5, V6, V7, V8,
    V9, V10, V11, V12, V13, V14, V15, V16, V17,
}
"#;

    // Separate third-party schema generator using convenience APIs, a non-Copy
    // accumulator, and a caller-supplied effect.
    let schema_lib_src = r#"
use core::meta::{ident_eq, ident_of}
use core::reflect::{
    Attr, AttrPayload, AttrValue, Field, FieldLabel, Reflect, TypeShape,
    attr_name, attr_payload, attr_value_view, field_label, fold_field_attrs, fold_fields,
    type_shape,
}

pub struct RenamePolicy {
    pub base_cost: usize,
}

// Intentionally NOT Copy: verifies fold_fields supports owned non-Copy state.
pub struct SchemaSummary {
    pub field_count: usize,
    pub renamed_count: usize,
    pub pos_index_sum: usize,
    pub cost: usize,
}

fn has_rename(_ f: Field) -> bool uses (Reflect) {
    fold_field_attrs(f, false, |found: own bool, a: Attr| {
        if found {
            return true
        }
        if !ident_eq(attr_name(a), ident_of("rename")) {
            return false
        }
        match attr_payload(a) {
            AttrPayload::Value(v) => match attr_value_view(v) {
                AttrValue::Str(_) => true,
                _ => false,
            },
            _ => false,
        }
    })
}

pub fn summarize_schema(_ t: Type) -> SchemaSummary uses (Reflect, p: RenamePolicy) {
    match type_shape(t) {
        TypeShape::Struct | TypeShape::Tuple => fold_fields(
            t,
            SchemaSummary { field_count: 0, renamed_count: 0, pos_index_sum: 0, cost: 0 },
            |acc: own SchemaSummary, f: Field| {
                let renamed = if has_rename(f) { 1 } else { 0 }
                let pos = match field_label(f) {
                    FieldLabel::Named(_) => 0,
                    FieldLabel::Positional(idx) => idx,
                }
                SchemaSummary {
                    field_count: acc.field_count + 1,
                    renamed_count: acc.renamed_count + renamed,
                    pos_index_sum: acc.pos_index_sum + pos,
                    cost: acc.cost + p.base_cost,
                }
            },
        ),
        _ => SchemaSummary { field_count: 0, renamed_count: 0, pos_index_sum: 0, cost: 0 },
    }
}
"#;

    // Separate third-party search library using only basic public primitives
    // with early return (stops at first matching field, never calls describe).
    let search_lib_src = r#"
use core::option::Option
use core::reflect::{Field, Reflect, field, field_count, field_ty, type_eq}

pub fn first_field_of_type(_ t: Type, _ target: Type) -> Option<Field> uses (Reflect) {
    let n = field_count(t)
    var i: usize = 0
    while i < n {
        let f = field(t, i)
        if type_eq(field_ty(f), target) {
            return Option::Some(f)
        }
        i += 1
    }
    Option::None
}
"#;

    let consumer_src = r#"
use core::assert
use core::meta::ident_len
use core::option::Option
use core::reflect::{
    Field, FieldLabel, Reflect, Variant, VariantShape,
    field, field_count, field_index, field_label, field_name, field_ty, field_type,
    fold_fields, fold_variants, type_eq, variant_shape,
}
use def_pkg::{LongAndWide, Sparse, User, WideEnum18}
use schema_lib::{RenamePolicy, SchemaSummary, summarize_schema}
use search_lib::first_field_of_type

pub const OUT: (usize, [u8; 4]) uses (Reflect) = {
    // 1. Third-party schema generator with non-Copy accumulator + caller effect
    let policy = RenamePolicy { base_cost: 3 }
    let summary: SchemaSummary = with (policy) {
        summarize_schema(User)
    }
    assert(summary.field_count == 3)
    assert(summary.renamed_count == 1)
    assert(summary.pos_index_sum == 0)
    assert(summary.cost == 9)

    // Hidden first field of Sparse still yields Positional(1) through schema_lib
    let sparse_summary: SchemaSummary = with (policy) {
        summarize_schema(Sparse)
    }
    assert(sparse_summary.field_count == 1)
    assert(sparse_summary.pos_index_sum == 1)
    assert(sparse_summary.cost == 3)

    // 2. Short-circuit field search never exposes private fields of Sparse
    assert(first_field_of_type(Sparse, u32).is_none())
    match first_field_of_type(Sparse, u64) {
        Option::Some(f) => {
            assert(field_index(f) == 1)
            match field_label(f) {
                FieldLabel::Named(_) => assert(false),
                FieldLabel::Positional(pos) => assert(pos == 1),
            }
        },
        Option::None => assert(false),
    }

    // 3. Laws: field_type(t, i) == field_ty(field(t, i)) and fold_fields order
    let n = field_count(User)
    var i: usize = 0
    while i < n {
        assert(type_eq(field_type(User, i), field_ty(field(User, i))))
        i += 1
    }
    let folded_sum = fold_fields(User, 0, |acc: own usize, f: Field| {
        acc * 10 + (field_index(f) + 1)
    })
    assert(folded_sum == 123)

    // 4. Full-fidelity traversal exceeds TypeDesc limits (45-byte ident, 20 fields, 18 variants)
    assert(field_count(LongAndWide) == 20)
    let long_f = field(LongAndWide, 0)
    assert(ident_len(field_name(long_f)) == 45)
    let enum_units = fold_variants(WideEnum18, 0, |acc: own usize, v: Variant| {
        match variant_shape(v) {
            VariantShape::Unit => acc + 1,
            _ => acc,
        }
    })
    assert(enum_units == 18)

    (1, [1, 0, 0, 0])
}
"#;

    let (db, url) = setup_multi_ingot(
        tmp.path(),
        Target::Evm,
        &[
            ("def_pkg", def_src, &[]),
            ("schema_lib", schema_lib_src, &[]),
            ("search_lib", search_lib_src, &[]),
            (
                "consumer",
                consumer_src,
                &[
                    ("def_pkg", "../def_pkg"),
                    ("schema_lib", "../schema_lib"),
                    ("search_lib", "../search_lib"),
                ],
            ),
        ],
        "consumer",
    );
    let (diags, text) = check_ingot_diags(&db, &url);
    assert!(diags.is_empty(), "unexpected diagnostics:\n{text}");
    assert_eq!(produce_ingot_const(&db, &url, "OUT").unwrap().bytes, &[1]);

    // Confirm describe bounds (>16 fields, >31-byte name) are limits of TypeDesc only.
    for (label, ty_name, expected) in [
        ("wide_fields", "LongAndWide", "MAX_FIELDS"),
        ("long_ident", "LongOnly", "MAX_NAME_LEN"),
    ] {
        let t = tempdir().unwrap();
        let con = format!(
            r#"
use core::reflect::{{Reflect, describe}}
use def_pkg::{ty_name}
pub const BAD: (usize, [u8; 4]) uses (Reflect) = {{
    let _ = describe({ty_name})
    (1, [1, 0, 0, 0])
}}
"#
        );
        let (db_b, url_b) = setup_multi_ingot(
            t.path(),
            Target::Evm,
            &[
                ("def_pkg", def_src, &[]),
                ("consumer", &con, &[("def_pkg", "../def_pkg")]),
            ],
            "consumer",
        );
        let err = produce_ingot_const(&db_b, &url_b, "BAD").unwrap_err();
        assert!(
            err.contains(expected),
            "{label}: expected {expected} limit error from describe, got:\n{err}"
        );
    }
}
