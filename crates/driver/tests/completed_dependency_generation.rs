use std::path::Path;

use common::{
    InputDb,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_ingots, init_ingot};
use url::Url;

const QUOTATION: &str = r#"quote {
    pub struct Row { VISIBILITY n: WIDTH }
    pub enum Tag { One, Two }
    pub trait Read { type Value }
}"#;
const REQUESTS: &str = "pub mod left with (P)\npub mod right with (P)";
const DEPENDENCY: &str = r#"
use core::meta::{Code, Generate, Item}

struct P {}
impl Generate for P {
    const fn generate() -> Code<Item> { BASE_QUOTE }
}
const RIGHT_WIDTH_INPUT: u8 = WIDE
struct Right {}
impl Generate for Right {
    const fn generate() -> Code<Item> {
        if RIGHT_WIDTH_INPUT == 1 { WIDE_QUOTE } else { BASE_QUOTE }
    }
}
"#;
const APPLICATION: &str = r#"
use core::meta::{Code, Generate, Item, type_of, variant_count}

struct Choose {}
impl Generate for Choose {
    const fn generate() -> Code<Item> {
        let row = type_of<dep::right::Row>()
        let tag = type_of<dep::right::Tag>()
        let variants = variant_count(tag)
        quote {
            pub type Chosen = ${row}
            pub type ChosenTag = ${tag}
            pub const VARIANTS: usize = ${variants}
        }
    }
}
pub mod selection with (Choose)

pub fn row(_ x: dep::right::Row) -> selection::Chosen { x }
pub fn tag(_ x: dep::right::Tag) -> selection::ChosenTag { x }
static_assert(selection::VARIANTS == 2)

struct Host {}
impl dep::left::Read for Host { type Value = u16 }
impl dep::right::Read for Host { type Value = u8 }

pub fn read_right(_ x: u8) -> <Host as dep::right::Read>::Value { x }
pub fn read_left(_ x: u16) -> <Host as dep::left::Read>::Value { x }
"#;
const INSPECT: &str = r#"
use core::derive::Derive
use core::meta::{Type, field_count, field, field_type}

trait Inspect {
    type Field
    const COUNT: usize
}
struct Inspector {}
impl Derive<trait Inspect> for Inspector {
    const fn interface(_ ty: Type) -> Code<Item> {
        let field_ty = field_type(field(ty, 0))
        quote { type Field = ${field_ty} }
    }
    const fn derive(_ ty: Type) -> Code<Item> {
        let count = field_count(ty)
        quote { const COUNT: usize = ${count} }
    }
}
impl Inspect for dep::right::Row with (Inspector)

pub fn inspect(_ x: WIDTH) -> <dep::right::Row as Inspect>::Field { x }
static_assert(<dep::right::Row as Inspect>::COUNT == 1)
"#;

fn package(root: &Path, name: &str, dependencies: &str, source: &str) -> Url {
    let directory = root.join(name);
    std::fs::create_dir_all(directory.join("src")).unwrap();
    std::fs::write(
        directory.join("fe.toml"),
        format!("[ingot]\nname = \"{name}\"\nversion = \"0.1.0\"\n[dependencies]\n{dependencies}"),
    )
    .unwrap();
    std::fs::write(directory.join("src/lib.fe"), source).unwrap();
    Url::from_directory_path(directory).unwrap()
}

fn row_quote(visibility: &str, width: &str) -> String {
    QUOTATION
        .replace("VISIBILITY", visibility)
        .replace("WIDTH", width)
}

fn dependency(requests: &str, quote: &str, wide: bool) -> String {
    let providers = DEPENDENCY
        .replace("BASE_QUOTE", quote)
        .replace("WIDE_QUOTE", &row_quote("pub", "u16"))
        .replace("WIDE", if wide { "1" } else { "0" });
    format!("{providers}\n{requests}")
}

fn update(db: &mut DriverDataBase, package: &Url, source: String) {
    let (_, errors) = parser::parse_source_file(&source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{package}: {errors:?}\n{source}");
    let workspace = db.workspace();
    workspace.update(db, package.join("src/lib.fe").unwrap(), source);
}

fn assert_prepared(db: &mut DriverDataBase, root: &Url) {
    assert!(
        prepare_ingots(db, std::slice::from_ref(root))
            .unwrap_or_else(|error| panic!("{}", error.located(db)))
    );
}

fn assert_checked(db: &mut DriverDataBase, root: &Url) {
    assert_prepared(db, root);
    let ingot = db.workspace().containing_ingot(db, root.clone()).unwrap();
    let diagnostics = db.run_on_ingot(ingot);
    assert!(
        !diagnostics.has_errors(db),
        "{}",
        diagnostics.format_diags(db)
    );
}

#[test]
fn completed_dependency_types_keep_their_placement() {
    let temp = tempfile::tempdir().unwrap();
    let public_row = row_quote("pub", "u8");
    let private_row = row_quote("", "u8");
    package(
        temp.path(),
        "writer",
        "",
        &format!(
            "use core::meta::{{Code, Item}}\npub const fn items() -> Code<Item> {{ {public_row} }}"
        ),
    );
    let dep = package(
        temp.path(),
        "dep",
        "writer = { path = \"../writer\" }\n",
        &dependency(REQUESTS, &public_row, false),
    );
    let with_inspect = |width| format!("{APPLICATION}\n{}", INSPECT.replace("WIDTH", width));
    let app = package(
        temp.path(),
        "app",
        "dep = { path = \"../dep\" }\n",
        &with_inspect("u8"),
    );
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    assert!(!init_ingot(&mut db, &app));
    assert_checked(&mut db, &app);

    for declaration in ["Row", "Tag"] {
        let wrong = APPLICATION.replace(
            &format!("_ x: dep::right::{declaration}"),
            &format!("_ x: dep::left::{declaration}"),
        );
        update(&mut db, &app, wrong);
        assert_prepared(&mut db, &app);
        let ingot = db.workspace().containing_ingot(&db, app.clone()).unwrap();
        let diagnostics = db.run_on_ingot(ingot);
        let report = diagnostics.format_diags(&db);
        assert!(
            diagnostics.has_errors(&db)
                && report.contains("type mismatch")
                && report.contains(declaration),
            "{report}"
        );
    }

    update(&mut db, &dep, dependency(REQUESTS, &private_row, false));
    update(&mut db, &app, APPLICATION.to_owned());
    assert_checked(&mut db, &app);
    update(&mut db, &app, with_inspect("u8"));
    let refusal = prepare_ingots(&mut db, std::slice::from_ref(&app))
        .expect_err("opening a Row with a private field must fail");
    assert!(
        refusal.cause.contains("field not visible"),
        "{}",
        refusal.located(&db)
    );

    let reversed = "pub mod right with (Right)\npub mod left with (P)";
    update(
        &mut db,
        &dep,
        dependency(reversed, "writer::items()", false),
    );
    assert_checked(&mut db, &app);

    update(&mut db, &dep, dependency(reversed, "writer::items()", true));
    update(&mut db, &app, with_inspect("u16"));
    assert_checked(&mut db, &app);

    update(
        &mut db,
        &dep,
        dependency("pub mod left with (P)", "writer::items()", true),
    );
    update(&mut db, &app, APPLICATION.to_owned());
    let missing = prepare_ingots(&mut db, std::slice::from_ref(&app))
        .expect_err("removing right must invalidate the frozen declarations");
    let report = missing.located(&db);
    assert!(
        report.contains("right")
            && (report.to_lowercase().contains("not found") || report.contains("undefined")),
        "{report}"
    );
}

#[test]
fn authored_subject_with_pending_field() {
    let temp = tempfile::tempdir().unwrap();
    let template = r#"
use core::derive::Derive
use core::meta::{Code, Generate, Item, Type, field_count, field, field_type}

struct Buffers {}
impl Generate for Buffers {
    const fn generate() -> Code<Item> { quote { pub struct GPUBuffer {} } }
}
pub mod gpu with (Buffers)
pub struct Pool { pub buf: gpu::GPUBuffer }

trait Arity { const fn arity() -> usize }
struct ArityOf {}
impl Derive<trait Arity> for ArityOf {
    const fn derive(_ ty: Type) -> Code<Item> {
        PROVIDER
    }
}
impl Arity for Pool with (ArityOf)
static_assert(<Pool as Arity>::arity() == 7)
"#;
    let nominal = template.replace("PROVIDER", "quote { const fn arity() -> usize { 7 } }");
    let app = package(temp.path(), "app", "", &nominal);
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    assert!(!init_ingot(&mut db, &app));
    assert_checked(&mut db, &app);

    for read in ["field_count(ty)", "field_type(field(ty, 0))"] {
        let structural = template.replace(
            "PROVIDER",
            &format!(
                "let _observed = {read}\n        quote {{ const fn arity() -> usize {{ 7 }} }}"
            ),
        );
        update(&mut db, &app, structural);
        let error = prepare_ingots(&mut db, std::slice::from_ref(&app))
            .expect_err("structural reflection demands the pending field");
        let report = error.located(&db);
        assert_eq!(
            error
                .individual_errors()
                .filter(|error| error.cause.contains("generation depends on pending module"))
                .count(),
            1,
            "{report}"
        );
        assert!(report.contains("gpu::GPUBuffer"), "{report}");
    }
}
