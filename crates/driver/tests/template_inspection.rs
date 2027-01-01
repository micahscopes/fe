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

fn check_standalone(name: &str, source: &str) -> (DriverDataBase, Vec<CompleteDiagnostic>, String) {
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Evm);
    let url = Url::parse(&format!("file:///{name}.fe")).unwrap();
    let file = db.workspace().touch(&mut db, url, Some(source.to_string()));
    let top_mod = db.top_mod(file);
    let mut diags: Vec<CompleteDiagnostic> = Vec::new();
    if let Some(ingot) = file.containing_ingot(&db) {
        diags.extend(
            ingot_generation_diagnostics(&db, ingot)
                .iter()
                .map(|d| d.to_complete(&db)),
        );
    }
    let hir_diags = db.run_on_top_mod(top_mod);
    diags.extend(hir_diags.finalize(&db));
    drop(hir_diags);
    let formatted = db.format_complete_diagnostics(&diags);
    (db, diags, formatted)
}

fn produce_standalone(name: &str, source: &str) -> Result<Artifact, String> {
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Evm);
    let url = Url::parse(&format!("file:///{name}.fe")).unwrap();
    let file = db.workspace().touch(&mut db, url, Some(source.to_string()));
    let top_mod = db.top_mod(file);
    produce_const_artifact(&db, top_mod, "OUT").map_err(|e| e.format(&db))
}

fn setup_two_ingot(
    dir: &std::path::Path,
    def_src: &str,
    consumer_src: &str,
) -> (DriverDataBase, Url) {
    let def_dir = dir.join("def_pkg");
    let consumer_dir = dir.join("consumer");
    fs::create_dir_all(def_dir.join("src")).unwrap();
    fs::create_dir_all(consumer_dir.join("src")).unwrap();
    fs::write(
        def_dir.join("fe.toml"),
        "[ingot]\nname = \"def_pkg\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(def_dir.join("src/lib.fe"), def_src).unwrap();
    fs::write(
        consumer_dir.join("fe.toml"),
        "[ingot]\nname = \"consumer\"\nversion = \"0.1.0\"\n[dependencies]\ndef_pkg = { path = \"../def_pkg\" }\n",
    )
    .unwrap();
    fs::write(consumer_dir.join("src/lib.fe"), consumer_src).unwrap();

    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Evm);
    let consumer_url = Url::from_directory_path(&consumer_dir).unwrap();
    assert!(
        !fe_driver::init_ingot(&mut db, &consumer_url),
        "init_ingot failed for {consumer_url}"
    );
    (db, consumer_url)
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

#[test]
fn authored_quote_inspection_edge_cases_and_single_eval() {
    let src = r#"
use core::marker::Copy
use core::meta::{
    Code, CodeCategory, CodeFragmentKind, DiagSite, Expr, FeHoleExpect, FeHoleValueKind,
    Fields, Ident, Item, TemplateHole, TemplateInspect, TemplateSource, TemplateTextMode,
    TemplateView, append, bind_local, code_fragment_kind, construct, empty, fail,
    ident_byte_at, ident_len, ident_of, init, string_literal, template_of,
}
use core::option::Option
use core::reflect::{Reflect, field, field_index, field_name}

pub struct Entry {
    pub count: u32,
}

fn push_byte(_ buf: mut [u8; 256], _ pos: mut usize, _ b: u8) {
    buf[pos] = b
    pos += 1
}

fn push_chunk(_ buf: mut [u8; 256], _ pos: mut usize, _ view: TemplateView, _ idx: usize) {
    let n = view.chunk_len(idx)
    var i: usize = 0
    while i < n {
        push_byte(mut buf, mut pos, view.chunk_byte_at(idx, i))
        i += 1
    }
}

fn bump(_ c: mut usize) -> usize {
    c += 1
    c
}

fn build_out() -> (usize, [u8; 256]) uses (Reflect) {
    let f = field(Entry, 0)
    let key = field_name(f)
    let position = field_index(f)

    // Authored quote with exact text, UTF-8, double spaces, comment, and fake hole in string.
    let code: Code<Item> = quote {
        // -- α  (keep both spaces) ${not_a_hole}
        pub const ${key}: usize = ${position}
    }
    let inspect = template_of(code)
    let view = match inspect {
        TemplateInspect::Authored(v) => v,
        TemplateInspect::NoAuthoredTemplate(_) => fail(DiagSite::Call, "expected authored"),
    }
    assert(view.text_mode() == TemplateTextMode::AuthoredSourceBytes)
    assert(view.code_category() == CodeCategory::Item)
    assert(view.chunk_count() == 3)
    assert(view.hole_count() == 2)

    let h0 = view.hole(0)
    let h1 = view.hole(1)
    assert(h0.ordinal() == 0)
    assert(!h0.is_spread())
    assert(h1.ordinal() == 1)
    assert(!h1.is_spread())
    match h0.expected() {
        FeHoleExpect::Ident => {}
        _ => fail(DiagSite::Call, "h0 expect"),
    }
    match h0.value_kind() {
        FeHoleValueKind::Ident => {}
        _ => fail(DiagSite::Call, "h0 value_kind"),
    }
    match h1.expected() {
        FeHoleExpect::Expr => {}
        _ => fail(DiagSite::Call, "h1 expect"),
    }
    match h1.value_kind() {
        FeHoleValueKind::Int => {}
        _ => fail(DiagSite::Call, "h1 value_kind"),
    }
    assert(ident_len(h0.as_ident()) == 5)
    assert(h1.as_usize() == 0)
    assert(h0.try_bool().is_none())

    // First hole, last hole, spread list, empty quote.
    let adj_a: Code<Fields> = quote fields { a: u8 }
    let adj_b: Code<Fields> = quote fields { b: bool }
    let adj: Code<Fields> = quote fields { ${..adj_a}, ${..adj_b} }
    let adj_view = match template_of(adj) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "adj"),
    }
    assert(adj_view.hole_count() == 2)
    assert(adj_view.chunk_len(0) == 1)
    assert(adj_view.chunk_len(1) == 2)
    assert(adj_view.chunk_len(2) == 1)
    let first_last: Code<Expr> = quote {${position}}
    let fl_view = match template_of(first_last) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "first_last"),
    }
    assert(fl_view.hole_count() == 1)
    assert(fl_view.chunk_len(0) == 0)
    assert(fl_view.chunk_len(1) == 0)
    let ah0 = adj_view.hole(0)
    assert(ah0.is_spread())
    match ah0.expected() {
        FeHoleExpect::Spread(CodeCategory::Fields) => {}
        _ => fail(DiagSite::Call, "spread expect"),
    }
    assert(ah0.try_code<Fields>().is_some())
    assert(ah0.try_code<Item>().is_none())

    let empty_q: Code<Expr> = quote {}
    let empty_view = match template_of(empty_q) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "empty_q"),
    }
    assert(empty_view.hole_count() == 0)
    assert(empty_view.chunk_count() == 1)
    assert(empty_view.chunk_len(0) == 0)

    // Single-evaluation proof: splice mutates counter exactly once even after repeated inspection.
    var eval_count: usize = 0
    let once_code = quote { ${bump(mut eval_count)} }
    let once_v1 = match template_of(once_code) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "once1"),
    }
    let once_v2 = match template_of(once_code) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "once2"),
    }
    assert(once_v1.hole(0).as_usize() == 1)
    assert(once_v2.hole(0).as_usize() == 1)
    assert(eval_count == 1)

    // Non-authored fragments report their real fragment kind.
    assert(code_fragment_kind(empty<Item>()) == CodeFragmentKind::Empty)
    assert(code_fragment_kind(append<Fields>(adj_a, adj_b)) == CodeFragmentKind::Append)
    assert(code_fragment_kind(init(quote { 1 })) == CodeFragmentKind::InitElem)
    assert(code_fragment_kind(string_literal("hi", 0, 2)) == CodeFragmentKind::StringLiteral)
    let ctor_code = construct(Entry, init(quote { 1 }))
    assert(code_fragment_kind(ctor_code) == CodeFragmentKind::Construct)
    let bound_code = bind_local(ident_of("x"), |b| quote stmts { let ${b.pattern()} = 1 })
    assert(code_fragment_kind(bound_code) == CodeFragmentKind::ClosedScope)
    match template_of(append<Fields>(adj_a, adj_b)) {
        TemplateInspect::NoAuthoredTemplate(CodeFragmentKind::Append) => {}
        _ => fail(DiagSite::Call, "expected Append"),
    }

    // String literal resembling a hole inside an authored quote is ignored.
    let fake_hole = quote { "${not_a_hole}" }
    let fake_view = match template_of(fake_hole) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "fake_hole"),
    }
    assert(fake_view.hole_count() == 0)

    // Emit the verbatim chunks of `code` separated by `|` for byte comparison.
    var out: [u8; 256] = [0; 256]
    var pos: usize = 0
    push_chunk(mut out, mut pos, view, 0)
    push_byte(mut out, mut pos, 124)
    push_chunk(mut out, mut pos, view, 1)
    push_byte(mut out, mut pos, 124)
    push_chunk(mut out, mut pos, view, 2)
    (pos, out)
}

pub const OUT: (usize, [u8; 256]) uses (Reflect) = build_out()
"#;
    let artifact = produce_standalone("authored_quote_inspect", src).expect("artifact");
    let text = std::str::from_utf8(&artifact.bytes).expect("utf8");
    assert!(
        text.contains("// -- α  (keep both spaces) ${not_a_hole}"),
        "missing preserved comment/utf8/spaces:\n{text}"
    );
    assert!(
        text.contains("pub const |: usize = |"),
        "expected exact chunks excluding splice text:\n{text}"
    );

    // Diagnostic anchor test: fail(hole.site(), "bad hole") points directly at `${bad_val}`.
    let diag_src = r#"
use core::meta::{DiagSite, TemplateInspect, fail, template_of}
fn run() -> usize {
    let bad_val: usize = 9
    let q = quote { 1 + ${bad_val} }
    let v = match template_of(q) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "nope"),
    }
    fail(v.hole(0).site(), "bad hole")
}
pub const BAD: usize = run()
"#;
    let (_, diags, diag_text) = check_standalone("hole_site_diag", diag_src);
    assert!(
        diags.iter().any(|d| d.message.contains("bad hole")),
        "expected bad hole diagnostic:\n{diag_text}"
    );
    assert!(
        diag_text.contains("${bad_val}"),
        "expected hole site anchor at ${{bad_val}}:\n{diag_text}"
    );

    // Cross-ingot private field and private type delegation fail closed on projection
    // while `value_kind()` succeeds.
    let tmp = tempdir().unwrap();
    let def_src = r#"
use core::meta::{Code, Expr, Ty}
use core::reflect::{Reflect, field}
struct Secret {
    hidden: u32,
}
pub struct Holder {
    secret: u32,
}
pub fn delegated_field_quote() -> Code<Expr> uses (Reflect) {
    let f = field(Holder, 0)
    quote { |h: Holder| h.${f} }
}
pub fn delegated_type_quote() -> Code<Ty> {
    quote type { ${Secret} }
}
"#;
    let consumer_field_src = r#"
use core::meta::{DiagSite, FeHoleValueKind, TemplateInspect, fail, template_of}
use core::reflect::{Reflect, field_index}
use def_pkg::delegated_field_quote
pub const LEAK_FIELD: usize uses (Reflect) = {
    let v = match template_of(delegated_field_quote()) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "no view"),
    }
    match v.hole(0).value_kind() {
        FeHoleValueKind::Field => field_index(v.hole(0).as_field()),
        _ => fail(DiagSite::Call, "wrong kind"),
    }
}
"#;
    let (db, consumer_url) = setup_two_ingot(tmp.path(), def_src, consumer_field_src);
    let def_ingot = db
        .workspace()
        .containing_ingot(
            &db,
            Url::from_directory_path(tmp.path().join("def_pkg")).unwrap(),
        )
        .unwrap();
    let def_diags = db.run_on_top_mod(def_ingot.root_mod(&db));
    let def_text = db.format_complete_diagnostics(&def_diags.finalize(&db));
    assert!(def_text.is_empty(), "def_pkg diags:\n{def_text}");
    let (_, text) = check_ingot_diags(&db, &consumer_url);
    assert!(
        text.contains("cannot inspect private field in template hole"),
        "expected private field rejection:\n{text}"
    );

    let tmp2 = tempdir().unwrap();
    let consumer_type_src = r#"
use core::meta::{DiagSite, FeHoleValueKind, TemplateInspect, fail, template_of}
use core::reflect::{Reflect, size_of}
use def_pkg::delegated_type_quote
pub const LEAK_TYPE: usize uses (Reflect) = {
    let v = match template_of(delegated_type_quote()) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "no view"),
    }
    match v.hole(0).value_kind() {
        FeHoleValueKind::Type => size_of(v.hole(0).as_type()),
        _ => fail(DiagSite::Call, "wrong kind"),
    }
}
"#;
    let (db2, consumer_url2) = setup_two_ingot(tmp2.path(), def_src, consumer_type_src);
    let def_ingot2 = db2
        .workspace()
        .containing_ingot(
            &db2,
            Url::from_directory_path(tmp2.path().join("def_pkg")).unwrap(),
        )
        .unwrap();
    let def_diags2 = db2.run_on_top_mod(def_ingot2.root_mod(&db2));
    let def_text2 = db2.format_complete_diagnostics(&def_diags2.finalize(&db2));
    assert!(def_text2.is_empty(), "def_pkg diags:\n{def_text2}");
    let (_, text2) = check_ingot_diags(&db2, &consumer_url2);
    assert!(
        text2.contains("cannot inspect private type in template hole"),
        "expected private type rejection:\n{text2}"
    );

    // Value-category inspection alone succeeds without exposing private declarations.
    let tmp3 = tempdir().unwrap();
    let consumer_kind_only_src = r#"
use core::meta::{DiagSite, FeHoleValueKind, TemplateInspect, fail, template_of}
use core::reflect::Reflect
use def_pkg::{delegated_field_quote, delegated_type_quote}
pub const FIELD_KIND_OK: bool uses (Reflect) = {
    let v = match template_of(delegated_field_quote()) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "no view"),
    }
    match v.hole(0).value_kind() {
        FeHoleValueKind::Field => true,
        _ => false,
    }
}
pub const TYPE_KIND_OK: bool = {
    let v = match template_of(delegated_type_quote()) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "no view"),
    }
    match v.hole(0).value_kind() {
        FeHoleValueKind::Type => true,
        _ => false,
    }
}
static_assert(FIELD_KIND_OK && TYPE_KIND_OK)
"#;
    let (db3, consumer_url3) = setup_two_ingot(tmp3.path(), def_src, consumer_kind_only_src);
    let (_, text3) = check_ingot_diags(&db3, &consumer_url3);
    assert!(
        text3.is_empty(),
        "expected kind-only reads to succeed:\n{text3}"
    );

    // CT-only escapes fail with error[3-0099].
    for (name, decl) in [
        ("escape_view", "pub const BAD: core::meta::TemplateView"),
        ("escape_hole", "pub const BAD: core::meta::TemplateHole"),
        (
            "escape_inspect",
            "pub const BAD: core::meta::TemplateInspect",
        ),
        ("escape_tmpl", "pub const BAD: core::meta::Template<u32>"),
        ("escape_site", "pub const BAD: core::meta::SourceSite"),
    ] {
        let (_, _, err_text) = check_standalone(name, decl);
        assert!(
            err_text.contains("error[3-0099]"),
            "{name} expected error[3-0099]:\n{err_text}"
        );
    }

    // End-to-end scope-escape check: neither Template<Code<Expr>> nor TemplateView
    // may smuggle an active `bind_local` binding past its closing callback.
    let escape_tmpl_src = r#"
use core::meta::{
    Code, Expr, ParamBinding, Stmts, Template, bind_local, ident_of, template_empty, template_hole,
}
fn save_tmpl(_ b: ParamBinding) -> Code<Stmts> uses (dst: mut Template<Code<Expr>>) {
    dst = template_hole<Code<Expr>>(b.value())
    quote stmts { let ${b.pattern()} = 1 }
}
fn leak() -> Template<Code<Expr>> {
    var escaped: Template<Code<Expr>> = template_empty<Code<Expr>>()
    with (Template<Code<Expr>> = mut escaped) {
        let _ = bind_local(ident_of("x"), save_tmpl)
    }
    escaped
}
pub const BAD: usize = leak().hole_count()
"#;
    let (_, _, escape_tmpl_text) = check_standalone("escape_template_scope", escape_tmpl_src);
    assert!(
        escape_tmpl_text.contains("scoped binding escaped its closing callback"),
        "expected Template scope-escape diagnostic:\n{escape_tmpl_text}"
    );

    let escape_view_src = r#"
use core::meta::{
    Code, DiagSite, ParamBinding, Stmts, TemplateInspect, TemplateView, bind_local, fail,
    ident_of, template_of,
}
fn save_view(_ b: ParamBinding) -> Code<Stmts> uses (dst: mut TemplateView) {
    dst = match template_of(quote { ${b.value()} }) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "no view"),
    }
    quote stmts { let ${b.pattern()} = 1 }
}
fn leak() -> usize {
    var escaped: TemplateView = match template_of(quote { 0 }) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "no view"),
    }
    with (TemplateView = mut escaped) {
        let _ = bind_local(ident_of("x"), save_view)
    }
    escaped.hole_count()
}
pub const BAD: usize = leak()
"#;
    let (_, _, escape_view_text) = check_standalone("escape_view_scope", escape_view_src);
    assert!(
        escape_view_text.contains("scoped binding escaped its closing callback"),
        "expected TemplateView scope-escape diagnostic:\n{escape_view_text}"
    );
}

#[test]
fn text_template_monoid_quote_template_and_asset_chunk() {
    let tmp = tempdir().unwrap();
    let pkg_dir = tmp.path().join("pkg");
    fs::create_dir_all(pkg_dir.join("src")).unwrap();
    fs::create_dir_all(pkg_dir.join("data")).unwrap();
    fs::write(
        pkg_dir.join("fe.toml"),
        "[ingot]\nname = \"pkg\"\nversion = \"0.1.0\"\nassets = [\"data/header.txt\"]\n",
    )
    .unwrap();
    fs::write(pkg_dir.join("data/header.txt"), "-- from asset\n").unwrap();
    fs::write(
        pkg_dir.join("src/lib.fe"),
        r#"
use core::asset::{Assets, open}
use core::marker::Copy
use core::meta::{
    DiagSite, Template, TemplateSource, TemplateTextMode, TemplateVisitor,
    template_append, template_asset, template_empty, template_hole, template_text,
    template_text_range, walk_template,
}

enum Hole {
    Word(u8),
}
impl Copy for Hole {}

struct Buf {
    bytes: [u8; 256],
    len: usize,
}
impl TemplateVisitor<Hole> for Buf {
    fn on_text_byte(mut self, _ byte: u8) {
        self.bytes[self.len] = byte
        self.len += 1
    }
    fn on_hole(mut self, _ ordinal: usize, _ hole: Hole, _ site: DiagSite) {
        match hole {
            Hole::Word(b) => {
                self.bytes[self.len] = b
                self.len += 1
            }
        }
    }
}

fn render(_ t: Template<Hole>) -> (usize, [u8; 256]) {
    var buf = Buf { bytes: [0; 256], len: 0 }
    walk_template(t, mut buf)
    (buf.len, buf.bytes)
}

fn build_all() -> (usize, [u8; 256]) uses (Assets) {
    let h = open("data/header.txt")
    let asset_t: Template<Hole> = template_asset<Hole>(h)
    assert(asset_t.text_mode() == TemplateTextMode::DecodedLiteralBytes)

    // Monoid laws check.
    let a = template_text<Hole, 3>("def")
    let e = template_empty<Hole>()
    let left_id = template_append(e, a)
    let right_id = template_append(a, e)
    assert(left_id.chunk_len(0) == 3)
    assert(right_id.chunk_len(0) == 3)

    let from_builder = template_append(
        template_append(
            template_text<Hole, 26>("-- α  (keep both spaces)\n"),
            template_hole<Hole>(Hole::Word(88)),
        ),
        template_text_range<Hole, 5>("!end?", 0, 4),
    )
    let from_sugar: Template<Hole> = quote template {
        "-- α  (keep both spaces)\n"
        ${Hole::Word(88)}
        "!end"
    }
    let b_out = render(from_builder)
    let s_out = render(from_sugar)
    assert(b_out.0 == s_out.0)
    var i: usize = 0
    while i < b_out.0 {
        assert(b_out.1[i] == s_out.1[i])
        i += 1
    }

    // Typed zero-hole quote template infers H from expected type.
    let plain: Template<Hole> = quote template { "plain\n" }
    assert(plain.hole_count() == 0)
    assert(plain.chunk_len(0) == 6)

    render(template_append(asset_t, from_sugar))
}

pub const OUT: (usize, [u8; 256]) uses (Assets) = build_all()
"#,
    )
    .unwrap();

    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Evm);
    let pkg_url = Url::from_directory_path(&pkg_dir).unwrap();
    assert!(
        !fe_driver::init_ingot(&mut db, &pkg_url),
        "init_ingot failed for {pkg_url}"
    );
    let ingot = db.workspace().containing_ingot(&db, pkg_url).unwrap();
    let artifact = produce_const_artifact(&db, ingot.root_mod(&db), "OUT")
        .map_err(|e| e.format(&db))
        .expect("artifact");
    assert_eq!(
        std::str::from_utf8(&artifact.bytes).unwrap(),
        "-- from asset\n-- α  (keep both spaces)\nX!end"
    );

    // Wrong hole type fails with type mismatch anchored at the hole.
    let wrong_hole_src = r#"
use core::meta::Template
pub const BAD: Template<u32> = quote template { "x" ${true} }
"#;
    let (_, diags, text) = check_standalone("wrong_template_hole", wrong_hole_src);
    assert!(
        diags
            .iter()
            .any(|d| d.message.to_lowercase().contains("mismatch")),
        "expected type mismatch for wrong template hole:\n{text}"
    );

    // Unconstrained zero-hole quote template requires type context.
    let unconstrained_src = r#"
pub fn f() {
    let _t = quote template { "plain" }
}
"#;
    let (_, diags2, text2) = check_standalone("unconstrained_template", unconstrained_src);
    assert!(
        !diags2.is_empty(),
        "expected type inference error for unconstrained quote template:\n{text2}"
    );
}

const SHARED_TEMPLATE_DATA_V1: &str = r#"
pub struct Config {
    pub alpha: u32,
}
"#;

const SHARED_TEMPLATE_DATA_V2: &str = r#"
pub struct Config {
    pub beta_renamed: u32,
}
"#;

const SHARED_TEMPLATE_CONSUMER: &str = r#"
use core::marker::Copy
use core::meta::{
    Code, DiagSite, Generate, Ident, Item, Template, TemplateHole, TemplateInspect,
    TemplateSource, TemplateVisitor, append, bind_local, bind_param, concat_items,
    empty, fail, fold_code, ident_byte_at, ident_len, ident_of, template_of, walk_template,
}
use core::num::IntDowncast
use core::reflect::{Reflect, field, field_count, field_index, field_name}
use def_pkg::Config

struct LeanBinder {
    scope_id: usize,
    ordinal: usize,
    label: Ident,
}
impl Copy for LeanBinder {}

struct LeanScope {
    id: usize,
    next_ordinal: usize,
}
impl Copy for LeanScope {}

impl LeanScope {
    fn new(_ id: usize) -> Self {
        Self { id, next_ordinal: 0 }
    }
    fn fresh(mut self, _ label: Ident) -> LeanBinder {
        let ord = self.next_ordinal
        self.next_ordinal += 1
        LeanBinder { scope_id: self.id, ordinal: ord, label }
    }
}

enum LeanHole {
    FieldName(Ident),
    BinderDecl(LeanBinder),
    BinderRef { active_scope: usize, binder: LeanBinder },
}
impl Copy for LeanHole {}

struct Collector {
    bytes: [u8; 512],
    len: usize,
}

impl Collector {
    fn push_byte(mut self, _ b: u8) {
        self.bytes[self.len] = b
        self.len += 1
    }
    fn push_ident(mut self, _ id: Ident) {
        let n = ident_len(id)
        var i: usize = 0
        while i < n {
            self.push_byte(ident_byte_at(id, i))
            i += 1
        }
    }
    fn push_usize(mut self, _ v: usize) {
        self.push_byte((48 + (v % 10)).downcast_truncate())
    }
}

struct FeVisitor {
    out: Collector,
}
impl TemplateVisitor<TemplateHole> for FeVisitor {
    fn on_text_byte(mut self, _ byte: u8) {
        self.out.push_byte(byte)
    }
    fn on_hole(mut self, _ ordinal: usize, _ hole: TemplateHole, _ site: DiagSite) {
        match hole.try_ident() {
            core::option::Option::Some(id) => self.out.push_ident(id),
            core::option::Option::None => match hole.try_usize() {
                core::option::Option::Some(v) => self.out.push_usize(v),
                core::option::Option::None => fail(site, "unexpected Fe hole"),
            },
        }
    }
}

struct LeanVisitor {
    out: Collector,
}
impl TemplateVisitor<LeanHole> for LeanVisitor {
    fn on_text_byte(mut self, _ byte: u8) {
        self.out.push_byte(byte)
    }
    fn on_hole(mut self, _ ordinal: usize, _ hole: LeanHole, _ site: DiagSite) {
        match hole {
            LeanHole::FieldName(id) => {
                self.out.push_byte(102)
                self.out.push_byte(101)
                self.out.push_byte(95)
                self.out.push_ident(id)
            }
            LeanHole::BinderDecl(b) => {
                self.out.push_ident(b.label)
                self.out.push_byte(95)
                self.out.push_usize(b.ordinal)
            }
            LeanHole::BinderRef { active_scope, binder } => {
                if active_scope != binder.scope_id {
                    fail(site, "foreign or escaped binder reference")
                }
                self.out.push_ident(binder.label)
                self.out.push_byte(95)
                self.out.push_usize(binder.ordinal)
            }
        }
    }
}

fn build_shared() -> (usize, [u8; 512]) uses (Reflect) {
    let f = field(Config, 0)
    let key = field_name(f)
    let pos = field_index(f)

    // Same reflected declaration feeds both authored Fe template and Lean template.
    let fe_code: Code<Item> = quote { pub const ${key}: usize = ${pos} }
    let fe_view = match template_of(fe_code) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "expected authored"),
    }

    var scope = LeanScope::new(1)
    let x0 = scope.fresh(ident_of("x"))
    let x1 = scope.fresh(ident_of("x"))
    let lean_tmpl: Template<LeanHole> = quote template {
        "-- α  (keep both spaces)\n"
        "def " ${LeanHole::FieldName(key)}
        " (" ${LeanHole::BinderDecl(x0)} " : Bool)"
        " (" ${LeanHole::BinderDecl(x1)} " : Bool) : Bool := "
        ${LeanHole::BinderRef { active_scope: scope.id, binder: x0 }}
        " && "
        ${LeanHole::BinderRef { active_scope: scope.id, binder: x1 }}
        "\n"
    }

    var fe_vis = FeVisitor { out: Collector { bytes: [0; 512], len: 0 } }
    walk_template(fe_view, mut fe_vis)
    var lean_vis = LeanVisitor { out: Collector { bytes: [0; 512], len: 0 } }
    walk_template(lean_tmpl, mut lean_vis)

    var combined: [u8; 512] = [0; 512]
    var n: usize = 0
    var i: usize = 0
    while i < fe_vis.out.len {
        combined[n] = fe_vis.out.bytes[i]
        n += 1
        i += 1
    }
    combined[n] = 10
    n += 1
    i = 0
    while i < lean_vis.out.len {
        combined[n] = lean_vis.out.bytes[i]
        n += 1
        i += 1
    }
    (n, combined)
}

pub const OUT: (usize, [u8; 512]) uses (Reflect) = build_shared()

struct FoldGen {}
impl Generate for FoldGen {
    fn generate() -> Code<Item> uses (Reflect) {
        let count = field_count(Config)
        let folded = fold_code<Item, _>(count, |i| {
            let f = field(Config, i)
            let name = field_name(f)
            let idx = field_index(f)
            quote { pub const ${name}: usize = ${idx} }
        })
        let steps = bind_local(ident_of("v"), |b| {
            let p = b.pattern()
            let v = b.value()
            quote stmts {
                let ${p}: usize = 7
                let answer: usize = ${v}
            }
        })
        let direct_pair = concat_items<2>([
            empty<Item>(),
            quote {
                pub const fn id() -> usize {
                    ${..steps}
                    answer
                }
            },
        ])
        append<Item>(folded, direct_pair)
    }
}

pub mod generated with (FoldGen)

struct DirectGen {}
impl Generate for DirectGen {
    fn generate() -> Code<Item> uses (Reflect) {
        let f = field(Config, 0)
        let name = field_name(f)
        let idx = field_index(f)
        let field_item: Code<Item> = quote { pub const ${name}: usize = ${idx} }
        let steps = bind_local(ident_of("v"), |b| {
            let p = b.pattern()
            let v = b.value()
            quote stmts {
                let ${p}: usize = 7
                let answer: usize = ${v}
            }
        })
        let fn_item: Code<Item> = quote {
            pub const fn id() -> usize {
                ${..steps}
                answer
            }
        }
        append<Item>(field_item, fn_item)
    }
}

pub mod direct with (DirectGen)

static_assert(generated::id() == direct::id())
static_assert(generated::id() == 7)
"#;

#[test]
fn shared_traversal_fe_and_lean_with_scoped_binders_and_rename() {
    let tmp = tempdir().unwrap();
    let (db, consumer_url) = setup_two_ingot(
        tmp.path(),
        SHARED_TEMPLATE_DATA_V1,
        SHARED_TEMPLATE_CONSUMER,
    );
    let (diags_v1, diag_text_v1) = check_ingot_diags(&db, &consumer_url);
    assert!(diags_v1.is_empty(), "v1 diags:\n{diag_text_v1}");
    let ingot = db
        .workspace()
        .containing_ingot(&db, consumer_url.clone())
        .unwrap();
    let a1 = produce_const_artifact(&db, ingot.root_mod(&db), "OUT")
        .map_err(|e| e.format(&db))
        .expect("v1 artifact");
    let t1 = std::str::from_utf8(&a1.bytes).unwrap();
    assert!(t1.contains("pub const alpha: usize = 0"), "{t1}");
    assert!(t1.contains("-- α  (keep both spaces)\n"), "{t1}");
    assert!(
        t1.contains("def fe_alpha (x_0 : Bool) (x_1 : Bool) : Bool := x_0 && x_1\n"),
        "{t1}"
    );

    // Rename field in def_pkg: both Fe view and Lean output track automatically.
    let tmp2 = tempdir().unwrap();
    let (db2, consumer_url2) = setup_two_ingot(
        tmp2.path(),
        SHARED_TEMPLATE_DATA_V2,
        SHARED_TEMPLATE_CONSUMER,
    );
    let (diags_v2, diag_text_v2) = check_ingot_diags(&db2, &consumer_url2);
    assert!(diags_v2.is_empty(), "v2 diags:\n{diag_text_v2}");
    let ingot2 = db2
        .workspace()
        .containing_ingot(&db2, consumer_url2)
        .unwrap();
    let a2 = produce_const_artifact(&db2, ingot2.root_mod(&db2), "OUT")
        .map_err(|e| e.format(&db2))
        .expect("v2 artifact");
    let t2 = std::str::from_utf8(&a2.bytes).unwrap();
    assert!(t2.contains("pub const beta_renamed: usize = 0"), "{t2}");
    assert!(
        t2.contains("def fe_beta_renamed (x_0 : Bool) (x_1 : Bool) : Bool := x_0 && x_1\n"),
        "{t2}"
    );

    // Foreign/escaped binder fails closed at its `quote template` hole site.
    let foreign_src = r#"
use core::marker::Copy
use core::meta::{DiagSite, Template, TemplateSource, TemplateVisitor, fail, walk_template}

struct Binder { scope_id: usize }
impl Copy for Binder {}
struct Ref { active: usize, binder: Binder }
impl Copy for Ref {}

struct V {}
impl TemplateVisitor<Ref> for V {
    fn on_text_byte(mut self, _ b: u8) {}
    fn on_hole(mut self, _ ord: usize, _ hole: Ref, _ site: DiagSite) {
        if hole.active != hole.binder.scope_id {
            fail(site, "foreign binder")
        }
    }
}

fn run() -> usize {
    let foreign = Binder { scope_id: 1 }
    let t: Template<Ref> = quote template {
        "body " ${Ref { active: 2, binder: foreign }}
    }
    var v = V {}
    walk_template(t, mut v)
    0
}
pub const BAD: usize = run()
"#;
    let (_, _, foreign_text) = check_standalone("foreign_binder_template", foreign_src);
    assert!(
        foreign_text.contains("foreign binder"),
        "expected foreign binder diagnostic:\n{foreign_text}"
    );
    assert!(
        foreign_text.contains("Ref { active: 2, binder: foreign }"),
        "expected diagnostic anchored at offending hole site:\n{foreign_text}"
    );

    // Callback-scoped escaped binder fails closed at its `quote template` hole site.
    let escaped_src = r#"
use core::functional::Fn
use core::marker::Copy
use core::meta::{DiagSite, Template, TemplateSource, TemplateVisitor, fail, walk_template}

struct Binder { scope_id: usize }
impl Copy for Binder {}
struct Ref { active: usize, binder: Binder }
impl Copy for Ref {}

fn with_binder<R, F: Fn(Binder) -> R>(_ scope_id: usize, _ f: F) -> R uses F::E {
    f(Binder { scope_id })
}

struct V {}
impl TemplateVisitor<Ref> for V {
    fn on_text_byte(mut self, _ b: u8) {}
    fn on_hole(mut self, _ ord: usize, _ hole: Ref, _ site: DiagSite) {
        if hole.active != hole.binder.scope_id {
            fail(site, "escaped binder")
        }
    }
}

fn run() -> usize {
    let escaped = with_binder(10, |b| b)
    let t: Template<Ref> = quote template {
        "body " ${Ref { active: 20, binder: escaped }}
    }
    var v = V {}
    walk_template(t, mut v)
    0
}
pub const BAD: usize = run()
"#;
    let (_, _, escaped_text) = check_standalone("escaped_binder_template", escaped_src);
    assert!(
        escaped_text.contains("escaped binder"),
        "expected escaped binder diagnostic:\n{escaped_text}"
    );
    assert!(
        escaped_text.contains("Ref { active: 20, binder: escaped }"),
        "expected diagnostic anchored at offending hole site:\n{escaped_text}"
    );
}

#[test]
#[ignore = "requires Lean 4.35.0 on PATH (run with --ignored)"]
fn lean_4_35_template_binder_and_decl_client() {
    let ver = Command::new("lean")
        .arg("--version")
        .output()
        .expect("lean executable");
    assert!(ver.status.success(), "lean --version failed");
    let ver_text = String::from_utf8_lossy(&ver.stdout);
    let ver_token = ver_text
        .split("version ")
        .nth(1)
        .and_then(|rest| rest.split([',', ' ', '\n', '\r']).next())
        .unwrap_or("");
    assert_eq!(ver_token, "4.35.0", "expected Lean 4.35.0, got: {ver_text}");

    let tmp = tempdir().unwrap();
    let (db, consumer_url) = setup_two_ingot(
        tmp.path(),
        SHARED_TEMPLATE_DATA_V1,
        SHARED_TEMPLATE_CONSUMER,
    );
    let ingot = db.workspace().containing_ingot(&db, consumer_url).unwrap();
    let artifact = produce_const_artifact(&db, ingot.root_mod(&db), "OUT")
        .map_err(|e| e.format(&db))
        .expect("artifact");
    let text = std::str::from_utf8(&artifact.bytes).unwrap();
    let lean_body = text.split('\n').skip(1).collect::<Vec<_>>().join("\n");
    let lean_path = tmp.path().join("TemplateCheck.lean");
    let client = format!(
        "{lean_body}\ntheorem check_alpha_tt : fe_alpha true true = true := rfl\ntheorem check_alpha_tf : fe_alpha true false = false := rfl\n"
    );
    fs::write(&lean_path, client).unwrap();
    let status = Command::new("lean")
        .arg(&lean_path)
        .output()
        .expect("run lean");
    assert!(
        status.status.success(),
        "lean check failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&status.stdout),
        String::from_utf8_lossy(&status.stderr)
    );
}

#[test]
fn gate2_regressions_charging_target_usize_scoped_roundtrip_scaling_and_delegation() {
    // P1 #1: hole-only doubling hits proportional structural limit before OOM.
    let hole_bomb_src = r#"
use core::meta::{template_append, template_hole}
fn bomb() -> usize {
    var t = template_hole<usize>(0)
    var i: usize = 0
    while i < 30 {
        t = template_append(t, t)
        i += 1
    }
    t.hole_count()
}
pub const OUT: usize = bomb()
"#;
    let (_, _, bomb_text) = check_standalone("hole_only_append_bomb", hole_bomb_src);
    assert!(
        bomb_text.contains("limit")
            || bomb_text.contains("budget")
            || bomb_text.contains("exceeded"),
        "expected limit diagnostic for hole-only append bomb:\n{bomb_text}"
    );

    // P1 #2: try_usize / as_usize are target-exact across signed negative, Wasm (32-bit), and EVM (256-bit).
    let neg_src = r#"
use core::meta::{DiagSite, TemplateInspect, fail, template_of}
fn run() -> bool {
    let n: i32 = -1
    let q = quote { ${n} }
    let v = match template_of(q) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "no view"),
    }
    v.hole(0).try_usize().is_none()
}
pub const OK: bool = run()
static_assert(OK)
"#;
    let (_, neg_diags, neg_text) = check_standalone("neg_try_usize", neg_src);
    assert!(
        neg_diags.is_empty(),
        "negative try_usize failed:\n{neg_text}"
    );

    let neg_strict_src = r#"
use core::meta::{DiagSite, TemplateInspect, fail, template_of}
fn run() -> usize {
    let n: i32 = -1
    let q = quote { ${n} }
    let v = match template_of(q) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "no view"),
    }
    v.hole(0).as_usize()
}
pub const BAD: usize = run()
"#;
    let (_, _, neg_strict_text) = check_standalone("neg_as_usize", neg_strict_src);
    assert!(
        neg_strict_text.contains("out of bounds"),
        "expected out-of-bounds for negative as_usize:\n{neg_strict_text}"
    );

    let check_with_target = |name: &str, target: Target, src: &str| {
        let mut db = DriverDataBase::default();
        db.compilation_settings().set_target(&mut db).to(target);
        let url = Url::parse(&format!("file:///{name}.fe")).unwrap();
        let file = db.workspace().touch(&mut db, url, Some(src.to_string()));
        let top_mod = db.top_mod(file);
        let diags = db.run_on_top_mod(top_mod);
        let formatted = db.format_complete_diagnostics(&diags.finalize(&db));
        assert!(
            formatted.is_empty(),
            "{name} ({target:?}) failed:\n{formatted}"
        );
    };

    let wasm_overflow_src = r#"
use core::meta::{DiagSite, TemplateInspect, fail, template_of}
fn run() -> bool {
    let big: u64 = 4294967296
    let q = quote { ${big} }
    let v = match template_of(q) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "no view"),
    }
    v.hole(0).try_usize().is_none()
}
pub const OK: bool = run()
static_assert(OK)
"#;
    check_with_target("wasm_usize_overflow", Target::Wasm, wasm_overflow_src);

    let evm_wide_src = r#"
use core::meta::{DiagSite, TemplateInspect, fail, template_of}
use core::option::Option
fn run() -> bool {
    let big: u128 = 18446744073709551616
    let q = quote { ${big} }
    let v = match template_of(q) {
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "no view"),
    }
    match v.hole(0).try_usize() {
        Option::Some(n) => n == (18446744073709551616 as usize),
        Option::None => false,
    }
}
pub const OK: bool = run()
static_assert(OK)
"#;
    check_with_target("evm_wide_usize", Target::Evm, evm_wide_src);

    // P1 #3: active scoped `Code<Expr>` round-trips cleanly through BOTH Template<Code<Expr>> and TemplateView.
    let roundtrip_src = r#"
use core::meta::{
    Code, DiagSite, Expr, Generate, Item, TemplateInspect, bind_local, fail,
    ident_of, template_hole, template_of,
}
use core::reflect::Reflect

struct RoundTripGen {}
impl Generate for RoundTripGen {
    fn generate() -> Code<Item> uses (Reflect) {
        let steps_tmpl = bind_local(ident_of("x"), |b| {
            let t = template_hole<Code<Expr>>(b.value())
            let recovered = t.hole_at(0)
            quote stmts {
                let ${b.pattern()}: usize = 11
                let out_tmpl: usize = ${recovered}
            }
        })
        let steps_view = bind_local(ident_of("y"), |b| {
            let q: Code<Expr> = quote { ${b.value()} }
            let v = match template_of(q) {
                TemplateInspect::Authored(v) => v,
                _ => fail(DiagSite::Call, "expected authored"),
            }
            let recovered = v.hole(0).as_code<Expr>()
            quote stmts {
                let ${b.pattern()}: usize = 31
                let out_view: usize = ${recovered}
            }
        })
        quote {
            pub const fn sum() -> usize {
                ${..steps_tmpl}
                ${..steps_view}
                out_tmpl + out_view
            }
        }
    }
}

pub mod rt with (RoundTripGen)
static_assert(rt::sum() == 42)
"#;
    let (_, rt_diags, rt_text) = check_standalone("scoped_template_roundtrip", roundtrip_src);
    assert!(rt_diags.is_empty(), "scoped roundtrip failed:\n{rt_text}");

    // P1 #4: O(1) Arc handles walk a 4 KiB asset and a 2 KiB authored quote body linearly.
    let tmp = tempdir().unwrap();
    let pkg_dir = tmp.path().join("scale_pkg");
    fs::create_dir_all(pkg_dir.join("src")).unwrap();
    fs::create_dir_all(pkg_dir.join("data")).unwrap();
    fs::write(
        pkg_dir.join("fe.toml"),
        "[ingot]\nname = \"scale_pkg\"\nversion = \"0.1.0\"\nassets = [\"data/blob.txt\"]\n",
    )
    .unwrap();
    let blob = "a".repeat(4096);
    fs::write(pkg_dir.join("data/blob.txt"), &blob).unwrap();
    let comment = "c".repeat(2048);
    let scale_src = format!(
        r#"
use core::asset::{{Assets, open}}
use core::meta::{{
    DiagSite, Template, TemplateInspect, TemplateSource, TemplateVisitor,
    fail, template_asset, template_of, walk_template,
}}

struct Counter {{
    bytes: usize,
}}
impl<H> TemplateVisitor<H> for Counter {{
    fn on_text_byte(mut self, _ b: u8) {{
        self.bytes += 1
    }}
    fn on_hole(mut self, _ ord: usize, _ h: H, _ site: DiagSite) {{}}
}}

fn asset_len() -> usize uses (Assets) {{
    let t: Template<usize> = template_asset<usize>(open("data/blob.txt"))
    var c = Counter {{ bytes: 0 }}
    walk_template(t, mut c)
    c.bytes
}}

fn quote_len() -> usize {{
    let q = quote {{
        // {comment}
        1
    }}
    let v = match template_of(q) {{
        TemplateInspect::Authored(v) => v,
        _ => fail(DiagSite::Call, "expected authored"),
    }}
    var c = Counter {{ bytes: 0 }}
    walk_template(v, mut c)
    c.bytes
}}

pub const ASSET_BYTES: usize uses (Assets) = asset_len()
pub const QUOTE_BYTES: usize = quote_len()
static_assert(ASSET_BYTES == 4096)
static_assert(QUOTE_BYTES > 2048)
"#
    );
    fs::write(pkg_dir.join("src/lib.fe"), scale_src).unwrap();
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Evm);
    let pkg_url = Url::from_directory_path(&pkg_dir).unwrap();
    assert!(!fe_driver::init_ingot(&mut db, &pkg_url), "init scale_pkg");
    let (_, scale_text) = check_ingot_diags(&db, &pkg_url);
    assert!(scale_text.is_empty(), "scaling test failed:\n{scale_text}");

    // Delta P1: repeated extraction of a large Copy array charges proportionally.
    let big_hole_src = r#"
use core::meta::template_hole
fn spin() -> usize {
    let arr: [u8; 4096] = [7; 4096]
    let t = template_hole<[u8; 4096]>(arr)
    var acc: usize = 0
    var i: usize = 0
    while i < 20000 {
        let out = t.hole_at(0)
        if out[0] == 7 {
            acc += 1
        }
        i += 1
    }
    acc
}
pub const OUT: usize = spin()
"#;
    let (_, _, big_hole_text) = check_standalone("big_aggregate_hole_at_charge", big_hole_src);
    assert!(
        big_hole_text.contains("step limit")
            || big_hole_text.contains("limit")
            || big_hole_text.contains("exceeded"),
        "expected step limit diagnostic for repeated large aggregate extraction:\n{big_hole_text}"
    );

    // P2 #5: explicit Template<Field> delegation carries the opaque Field handle
    // across ingots without triggering TemplateView's extraction guard (so the
    // owning ingot can inspect it), while direct inspection by an unauthorized
    // caller still fails closed on live caller visibility.
    let tmp_deleg = tempdir().unwrap();
    let def_deleg = r#"
use core::meta::{Template, template_hole}
use core::reflect::{Field, Reflect, field, field_index}
pub struct Boxed {
    value: u32,
}
pub fn wrap_field() -> Template<Field> uses (Reflect) {
    template_hole<Field>(field(Boxed, 0))
}
pub fn owner_field_index(_ f: Field) -> usize uses (Reflect) {
    field_index(f)
}
"#;
    let consumer_deleg_ok = r#"
use core::reflect::Reflect
use def_pkg::{owner_field_index, wrap_field}
pub const IDX: usize uses (Reflect) = owner_field_index(wrap_field().hole_at(0))
static_assert(IDX == 0)
"#;
    let (db_deleg, url_deleg) = setup_two_ingot(tmp_deleg.path(), def_deleg, consumer_deleg_ok);
    let (_, deleg_text) = check_ingot_diags(&db_deleg, &url_deleg);
    assert!(
        deleg_text.is_empty(),
        "explicit Template<Field> opaque handle round-trip failed:\n{deleg_text}"
    );

    let tmp_deleg_deny = tempdir().unwrap();
    let consumer_deleg_deny = r#"
use core::reflect::{Reflect, field_index}
use def_pkg::wrap_field
pub const IDX: usize uses (Reflect) = field_index(wrap_field().hole_at(0))
"#;
    let (db_deny, url_deny) =
        setup_two_ingot(tmp_deleg_deny.path(), def_deleg, consumer_deleg_deny);
    let (_, deny_text) = check_ingot_diags(&db_deny, &url_deny);
    assert!(
        deny_text.contains("cannot inspect inaccessible field"),
        "expected inaccessible field denial for unauthorized Template<Field> inspection:\n{deny_text}"
    );
}
