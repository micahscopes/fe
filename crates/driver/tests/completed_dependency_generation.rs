use std::path::Path;

use common::{
    InputDb,
    diagnostics::{DiagnosticPass, GlobalErrorCode, Severity},
    file::File,
    ingot::Stage,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{
    DriverDataBase,
    generation::{GenerationError, prepare_ingots, prepare_ingots_by_package},
    init_ingot,
};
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

fn package_file(db: &DriverDataBase, package: &Url) -> File {
    db.workspace()
        .get(db, &package.join("src/lib.fe").unwrap())
        .unwrap()
}

fn assert_left_types_fail(db: &mut DriverDataBase, app: &Url, source: &str) {
    for declaration in ["Row", "Tag"] {
        let wrong = source.replace(
            &format!("_ x: dep::right::{declaration}"),
            &format!("_ x: dep::left::{declaration}"),
        );
        update(db, app, wrong);
        assert_prepared(db, app);
        let ingot = db.workspace().containing_ingot(db, app.clone()).unwrap();
        let diagnostics = db.run_on_ingot(ingot);
        let report = diagnostics.format_diags(db);
        assert!(
            diagnostics.has_errors(db)
                && report.contains("type mismatch")
                && report.contains(declaration),
            "{report}"
        );
    }
    update(db, app, source.to_owned());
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

    assert_left_types_fail(&mut db, &app, &with_inspect("u8"));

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

    assert_left_types_fail(&mut db, &app, &with_inspect("u8"));
    assert_checked(&mut db, &app);
    let unchanged = package_file(&db, &app).text(&db).clone();
    update(&mut db, &dep, dependency(reversed, "writer::items()", true));
    assert_eq!(package_file(&db, &app).text(&db), &unchanged);
    assert_prepared(&mut db, &app);
    let ingot = db.workspace().containing_ingot(&db, app.clone()).unwrap();
    let diagnostics = db.run_on_ingot(ingot);
    let report = diagnostics.format_diags(&db);
    assert!(
        diagnostics.has_errors(&db)
            && report.contains("type mismatch")
            && report.contains("u16")
            && report.contains("u8")
            && report.contains("Inspect"),
        "{report}"
    );

    drop(diagnostics);
    update(&mut db, &app, with_inspect("u16"));
    assert_left_types_fail(&mut db, &app, &with_inspect("u16"));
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

    for (body, demand) in [
        (
            "let count = field_count(ty)\n        quote { const fn arity() -> usize { ${count} } }",
            "field_count(ty)",
        ),
        (
            "let _observed = field_type(field(ty, 0))\n        quote { const fn arity() -> usize { 7 } }",
            "field(ty, 0)",
        ),
    ] {
        let structural = template.replace("PROVIDER", body);
        update(&mut db, &app, structural.clone());
        let error = prepare_ingots(&mut db, std::slice::from_ref(&app))
            .expect_err("structural reflection demands the pending field");
        let report = error.located(&db);
        let diagnostics: Vec<_> = GenerationError::merged_errors([&error])
            .iter()
            .flat_map(|error| error.complete_diagnostics(&db))
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect();
        let [diagnostic] = diagnostics.as_slice() else {
            panic!("expected one structural error: {report}");
        };
        assert_eq!(
            diagnostic.error_code,
            GlobalErrorCode::new(DiagnosticPass::Derive, 0),
            "{report}"
        );
        assert_eq!(diagnostic.message, "generation depends on pending module");
        let file = package_file(&db, &app);
        let mut actual: Vec<_> = diagnostic
            .sub_diagnostics
            .iter()
            .map(|label| {
                let span = label
                    .span
                    .as_ref()
                    .expect("located structural diagnostic label");
                assert_eq!(span.file, file, "{report}");
                (span.range.start(), span.range.end(), label.is_primary())
            })
            .collect();
        actual.sort();
        let mut expected: Vec<_> = [
            (demand, true),
            ("gpu::GPUBuffer", false),
            ("pub mod gpu with (Buffers)", false),
            ("impl Arity for Pool with (ArityOf)", false),
        ]
        .into_iter()
        .map(|(text, primary)| {
            let start = structural.find(text).unwrap();
            (
                u32::try_from(start).unwrap().into(),
                u32::try_from(start + text.len()).unwrap().into(),
                primary,
            )
        })
        .collect();
        expected.sort();
        assert_eq!(actual, expected, "{report}");
    }
}

#[test]
fn completed_dependency_values_stop_at_failed_publication() {
    let temp = tempfile::tempdir().unwrap();
    let values = r#"
use core::meta::{Code, Generate, Item}
struct Source {}
impl Generate for Source {
    const fn generate() -> Code<Item> { quote { pub const N: u256 = 6 } }
}
pub mod made with (Source)
"#;
    let dep = package(temp.path(), "dep", "", values);
    let app = package(
        temp.path(),
        "app",
        "dep = { path = \"../dep\" }\n",
        r#"
use core::meta::{Code, Generate, Item}
struct Reader {}
impl Generate for Reader {
    const fn generate() -> Code<Item> {
        let value = dep::made::N
        quote { pub const X: u256 = ${value} }
    }
}
pub mod selected with (Reader)
static_assert(selected::X == 6)
"#,
    );
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    assert!(!init_ingot(&mut db, &app));
    assert_checked(&mut db, &app);

    update(
        &mut db,
        &dep,
        format!(
            "{values}{}",
            r#"
struct Broken {}
impl Generate for Broken {
    const fn generate() -> Code<Item> {
        let value = broken::MISSING
        quote { pub const VALUE: u256 = ${value} }
    }
}
pub mod broken with (Broken)
"#,
        ),
    );
    let results = prepare_ingots_by_package(&mut db, std::slice::from_ref(&app));
    for (package, expected) in [
        (&dep, "generation depends on pending module"),
        (&app, "a dependency could not be prepared"),
    ] {
        let error = results
            .iter()
            .find(|(root, _)| root == package)
            .unwrap()
            .1
            .as_ref()
            .expect_err("a failed dependency must block downstream preparation");
        assert!(error.cause.contains(expected), "{}", error.located(&db));
        assert!(
            common::generation::plans_for(&db, package_file(&db, package), Stage::Prepared)
                .is_none(),
            "failed preparation left a published plan for {package}"
        );
    }

    update(&mut db, &dep, values.to_owned());
    assert_checked(&mut db, &app);
}

#[test]
fn completed_dependency_pool_reflects_its_actual_buffer() {
    let temp = tempfile::tempdir().unwrap();
    let dependency = r#"
use core::meta::{Code, Generate, Item}
struct Buffers {}
impl Generate for Buffers {
    const fn generate() -> Code<Item> { quote { pub struct GPUBuffer {} } }
}
pub mod left with (Buffers)
pub mod right with (Buffers)
pub struct Pool { pub buf: right::GPUBuffer }
"#;
    let dep = package(temp.path(), "dep", "", dependency);
    let consumer = format!(
        "use core::meta::{{Code, Item}}\n{INSPECT}{}",
        "pub fn opaque(_ pool: dep::Pool) -> dep::Pool { pool }\n"
    )
    .replace("dep::right::Row", "dep::Pool")
    .replace("WIDTH", "dep::right::GPUBuffer");
    let app = package(
        temp.path(),
        "app",
        "dep = { path = \"../dep\" }\n",
        &consumer,
    );
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    assert!(!init_ingot(&mut db, &app));
    assert_checked(&mut db, &app);

    update(
        &mut db,
        &app,
        consumer.replace("_ x: dep::right::GPUBuffer", "_ x: dep::left::GPUBuffer"),
    );
    assert_prepared(&mut db, &app);
    let ingot = db.workspace().containing_ingot(&db, app.clone()).unwrap();
    let diagnostics = db.run_on_ingot(ingot);
    let report = diagnostics.format_diags(&db);
    assert!(
        diagnostics.has_errors(&db)
            && report.contains("type mismatch")
            && report.contains("GPUBuffer"),
        "{report}"
    );

    drop(diagnostics);
    update(&mut db, &app, consumer);
    assert_checked(&mut db, &app);
    update(&mut db, &dep, dependency.replace("pub buf:", "buf:"));
    let refusal = prepare_ingots(&mut db, std::slice::from_ref(&app))
        .expect_err("opening a Pool with a private field must fail");
    assert!(
        refusal.cause.contains("field not visible"),
        "{}",
        refusal.located(&db)
    );
}

#[test]
fn dependency_helper_captures_its_completed_generated_type() {
    let temp = tempfile::tempdir().unwrap();
    let dependency_source = format!(
        "{}\n{}",
        dependency(REQUESTS, &row_quote("pub", "u8"), false),
        r#"
use core::meta::Ty
pub const fn capture<T>() -> Code<Ty> { quote type { T } }
"#,
    );
    package(temp.path(), "dep", "", &dependency_source);
    let application = r#"
use core::meta::{Code, Generate, Item}
struct Choose {}
impl Generate for Choose {
    const fn generate() -> Code<Item> {
        let captured = dep::capture<dep::right::Row>()
        quote { pub type Chosen = ${captured} }
    }
}
pub mod selection with (Choose)

pub fn row(_ value: dep::right::Row) -> selection::Chosen { value }
"#;
    let app = package(
        temp.path(),
        "app",
        "dep = { path = \"../dep\" }\n",
        application,
    );
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    assert!(!init_ingot(&mut db, &app));
    assert_checked(&mut db, &app);

    update(
        &mut db,
        &app,
        application.replace("_ value: dep::right::Row", "_ value: dep::left::Row"),
    );
    assert_prepared(&mut db, &app);
    let ingot = db.workspace().containing_ingot(&db, app.clone()).unwrap();
    let diagnostics = db.run_on_ingot(ingot);
    let report = diagnostics.format_diags(&db);
    let errors: Vec<_> = report
        .lines()
        .filter(|line| line.starts_with("error["))
        .collect();
    let [error] = errors.as_slice() else {
        panic!("expected one assignment error: {report}");
    };
    assert!(
        error.contains("type mismatch") && report.contains("dep::left::Row"),
        "{report}"
    );
}
